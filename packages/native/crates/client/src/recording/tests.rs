use super::*;
use crate::demo;

const NOW: Millis = 1_767_225_600_000.0;
const LEAD: &str = "ses_demo_lead";

fn finished() -> Store {
    let seed = demo::seed(NOW);
    let mut store = opened(&seed);
    for beat in demo::script(NOW) {
        store.apply(&beat.event);
    }
    store
}

fn opened(seed: &Seed) -> Store {
    let mut store = Store::default();
    store.set_sessions(seed.sessions.clone());
    for (id, messages) in &seed.messages {
        store.set_messages(id, messages.clone(), None);
    }
    store.agents = seed.agents.clone();
    store.models = seed.models.clone();
    store.providers = seed.providers.clone();
    store
}

fn replayed(recording: &Recording) -> Store {
    let mut store = opened(&recording.seed(NOW));
    let mut last = 0.0;
    for beat in recording.beats(NOW) {
        assert!(beat.event.created >= last);
        last = beat.event.created;
        assert!(!store.apply(&beat.event).is_empty(), "{} changed nothing", beat.event.kind);
    }
    store
}

/// Every transcript of the family as JSON without its times.
fn bodies(store: &Store, root: &str) -> Vec<(String, Vec<Value>)> {
    fn bare(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.remove("time");
                map.values_mut().for_each(bare);
            }
            Value::Array(items) => items.iter_mut().for_each(bare),
            _ => {}
        }
    }
    Family::gather(store, root)
        .unwrap()
        .sessions
        .into_iter()
        .map(|(info, messages)| {
            let messages = messages
                .iter()
                .map(|message| {
                    let mut value = serde_json::to_value(message).unwrap();
                    bare(&mut value);
                    value
                })
                .collect();
            (info.id.to_string(), messages)
        })
        .collect()
}

fn family() -> Family {
    Family::gather(&finished(), LEAD).unwrap()
}

#[test]
fn a_recorded_demo_replays_to_the_same_transcripts() {
    let store = finished();
    let recording = derive(&family()).unwrap();
    let again = Recording::parse(&recording.write().unwrap()).unwrap();
    let replay = replayed(&again);
    assert_eq!(bodies(&replay, LEAD), bodies(&store, LEAD));
    for (id, _) in bodies(&store, LEAD) {
        let (was, is) = (&store.session(&id).unwrap(), &replay.session(&id).unwrap());
        assert_eq!((is.run, is.info.outcome), (was.run, was.info.outcome), "{id}");
        assert_eq!((is.info.cost, is.info.tokens), (was.info.cost, was.info.tokens), "{id}");
        assert_eq!(
            (&is.info.title, &is.info.agent, &is.info.parent),
            (&was.info.title, &was.info.agent, &was.info.parent)
        );
    }
    assert_eq!(replay.sessions.len(), 5, "only the recorded family is in the file");
}

#[test]
fn the_cleaned_file_differs_only_by_what_was_replaced() {
    let owner = Owner { home: Some(r"C:\work".into()), ..Owner::default() };
    let recording = record(family(), &owner, false).unwrap();
    let mut redactor = Redactor::new(&owner, &family().folders());
    let wanted: Vec<_> = bodies(&finished(), LEAD)
        .into_iter()
        .map(|(id, messages)| (id, messages.into_iter().map(|message| redactor.value(message)).collect::<Vec<_>>()))
        .collect();
    assert_eq!(bodies(&replayed(&recording), LEAD), wanted);
    let text = recording.write().unwrap();
    assert!(!text.contains("work\\\\harbor") && text.contains(r"C:\\demo\\project"));
    assert!(recording.replaced["project folder"] > 0);
}

#[test]
fn replay_keeps_the_order_and_shortens_the_waits() {
    let recording = derive(&family()).unwrap();
    assert!(recording.events.iter().all(|event| event.after <= 2_500));
    assert!(recording.squeeze.waits_shortened > 0 && recording.squeeze.time_removed_ms > 60_000);
    assert_eq!(recording.squeeze.longest_wait_ms, 2_500);
    assert!(recording.length() < 31 * 60_000);
    let replay = replayed(&recording);
    for (id, transcript) in &replay.transcripts {
        assert!(transcript.messages.windows(2).all(|pair| pair[0].time.created <= pair[1].time.created), "{id}");
    }
}

#[test]
fn an_agent_appears_when_it_was_started_not_before() {
    let recording = derive(&family()).unwrap();
    assert_eq!(recording.sessions.len(), 1);
    let created: Vec<_> = recording.events.iter().filter(|event| event.kind == "session.created").collect();
    assert_eq!(created.len(), 4);
    let first = recording.events.iter().position(|event| event.kind == "session.created").unwrap();
    assert!(first > 0);
}

#[test]
fn long_text_is_typed_out_and_whole_in_the_file() {
    let recording = derive(&family()).unwrap();
    assert!(recording.events.iter().all(|event| !event.kind.ends_with(".delta")));
    let beats = recording.beats(NOW);
    assert!(beats.iter().filter(|beat| beat.event.kind == "session.text.delta").count() > 20);
    let total: u64 = beats.iter().map(|beat| beat.after).sum();
    assert_eq!(total, recording.length());
}

fn private_session() -> Family {
    let info: SessionInfo = serde_json::from_value(json!({
        "id": "ses_1", "projectID": "9f86d081884c7d659a2f", "title": "Fix maren's login", "agent": "coder",
        "location": {"directory": "/home/maren/harbor"}, "metadata": {"note": "do not share"},
        "revert": {"messageID": "x", "files": [{"file": "a", "patch": "PATCHED"}]},
    }))
    .unwrap();
    let messages: Vec<Message> = serde_json::from_value(json!([
        {"id": "msg_1", "type": "user", "text": "look in /home/maren/harbor, mail maren@harbor.dev", "time": {"created": 1000},
         "files": [{"name": "shot.png", "mime": "image/png", "data": "QUJDREVG"}]},
        {"id": "msg_2", "type": "system", "text": "PRIVATE RULES", "description": "Instructions updated: AGENTS.md", "time": {"created": 1100}},
        {"id": "msg_3", "type": "assistant", "agent": "coder", "model": {"id": "m", "providerID": "p"},
         "time": {"created": 2000, "completed": 9000}, "finish": "stop", "cost": 0.1, "tokens": {"input": 5},
         "content": [
            {"type": "tool", "id": "a", "name": "read", "time": {"created": 2100, "ran": 2200, "completed": 2300},
             "state": {"status": "completed", "input": {"path": "/home/maren/harbor/.env"},
                       "content": [{"type": "text", "text": "DB_PASSWORD=hunter2\nFILEBODY"}], "metadata": {"lines": 2, "preview": "FILEBODY"}}},
            {"type": "tool", "id": "b", "name": "edit", "time": {"created": 2400, "ran": 2500, "completed": 2600},
             "state": {"status": "completed", "input": {"filePath": "/home/maren/harbor/a.ts", "oldString": "OLDTEXT", "newString": "NEWTEXT"},
                       "content": [{"type": "file", "uri": "data:text/plain,FILEBODY"}], "metadata": {"diff": "DIFFTEXT", "additions": 3, "nested": {"output": "FILEBODY", "exit": 0}}}},
            {"type": "tool", "id": "c", "name": "shell", "time": {"created": 2700, "ran": 2800, "completed": 2900},
             "state": {"status": "error", "input": {"command": "cat <<EOF > x\nHEREDOC\nEOF", "edits": [{"text": "FILEBODY"}]},
                       "error": {"type": "exit", "message": "ERRORTEXT"}, "metadata": "FILEBODY"}},
            {"type": "text", "text": "Your key is sk-ant-api03-AbCdEf0123456789"}
         ]},
        {"id": "msg_4", "type": "shell", "command": "env", "status": "exited", "exit": 0, "shellID": "s", "time": {"created": 9100, "completed": 9200},
         "output": {"output": "ENVDUMP=1", "truncated": false}},
        {"id": "msg_5", "type": "idle", "outcome": "succeeded", "time": {"created": 9300}}
    ]))
    .unwrap();
    let mut store = Store::default();
    store.put_session(info);
    store.set_messages(&"ses_1".into(), messages, None);
    Family::gather(&store, "ses_1").unwrap()
}

fn maren() -> Owner {
    Owner { home: Some("/home/maren".into()), user: Some("maren".into()), computer: None }
}

#[test]
fn private_things_never_reach_the_file() {
    for leave_out in [true, false] {
        let recording = record(private_session(), &maren(), leave_out).unwrap();
        let text = recording.write().unwrap();
        for gone in ["maren", "hunter2", "sk-ant", "9f86d08", "do not share", "PATCHED"] {
            assert!(!text.contains(gone), "{gone} is in the file");
        }
        assert_eq!(recording.title, "Fix user's login");
        assert_eq!(recording.tool_output_left_out, leave_out);
        for kind in ["project folder", "user name", "secret", "email address"] {
            assert!(recording.replaced.contains_key(kind), "{kind}");
        }
        Recording::parse(&text).unwrap();
    }
}

#[test]
fn tool_output_and_file_contents_are_left_out() {
    let recording = record(private_session(), &maren(), true).unwrap();
    let text = recording.write().unwrap();
    for gone in
        ["FILEBODY", "OLDTEXT", "NEWTEXT", "DIFFTEXT", "HEREDOC", "ERRORTEXT", "ENVDUMP", "PRIVATE RULES", "QUJDREVG"]
    {
        assert!(!text.contains(gone), "{gone} is in the file");
    }
    for kept in ["/demo/project/a.ts", "cat <<EOF > x ...", "\"additions\": 3", "\"lines\": 2", "shot.png"] {
        assert!(text.contains(kept), "{kept} is missing");
    }
    assert!(recording.replaced["tool output or file text"] >= 5);
    let whole = record(private_session(), &maren(), false).unwrap().write().unwrap();
    assert!(whole.contains("FILEBODY") && whole.contains("NEWTEXT"));
}

#[test]
fn every_kind_of_message_survives() {
    let mut store = Store::default();
    let family = private_session();
    let (info, messages) = family.sessions[0].clone();
    store.put_session(info);
    store.set_messages(&"ses_1".into(), messages, None);
    let recording = derive(&family).unwrap();
    assert_eq!(bodies(&replayed(&recording), "ses_1"), bodies(&store, "ses_1"));
}

#[test]
fn a_session_without_a_saved_end_stops_unless_it_still_runs() {
    let mut family = private_session();
    family.sessions[0].1.pop();
    let ends = |family: &Family| {
        derive(family).unwrap().events.iter().any(|event| event.kind == "session.execution.succeeded")
    };
    assert!(ends(&family));
    family.running.insert("ses_1".into());
    assert!(!ends(&family));
}

#[test]
fn nothing_to_record_is_said_in_words() {
    let mut store = Store::default();
    assert!(Family::gather(&store, "ses_1").is_none());
    store.put_session(private_session().sessions[0].0.clone());
    let family = Family::gather(&store, "ses_1").unwrap();
    assert!(family.incomplete);
    assert!(derive(&family).unwrap_err().contains("no messages"));
}

#[test]
fn broken_files_are_refused_in_words() {
    let good = derive(&family()).unwrap().write().unwrap();
    let mut value: Value = serde_json::from_str(&good).unwrap();
    let mut refused = |key: &str, change: Value| {
        let old = std::mem::replace(&mut value[key], change);
        let error = Recording::parse(&value.to_string()).unwrap_err();
        value[key] = old;
        error
    };
    assert!(refused("version", json!(2)).contains("newer version"));
    assert!(refused("version", json!("one")).contains("which version"));
    assert!(refused("format", json!("other")).contains("not a BanyanCode demo"));
    assert!(refused("active", json!("ses_gone")).contains("should open on"));
    assert!(refused("events", json!([])).contains("nothing to play"));
    assert!(refused("events", json!(4)).contains("wrong shape"));
    let foreign = json!([{"after": 0, "id": "x", "type": "rpc.thing", "data": {}}]);
    assert!(refused("events", foreign).contains("rpc.thing"));
    assert!(Recording::parse("[]").unwrap_err().contains("not a BanyanCode demo"));
    assert!(Recording::parse("").unwrap_err().contains("cut short"));
    assert!(Recording::parse(&good[..good.len() / 2]).unwrap_err().contains("cut short"));
    assert!(Recording::parse(&format!("\u{feff}{good}")).is_ok());
}

#[test]
fn a_hostile_file_plays_without_harm() {
    let mut recording = derive(&family()).unwrap();
    recording.events = vec![
        Timed { after: u64::MAX, id: "a".into(), kind: "session.text.started".into(), data: Value::Null },
        Timed { after: u64::MAX, id: "b".into(), kind: "session.text.ended".into(), data: json!([1]) },
        Timed { after: 5, id: "c".into(), kind: "session.step.started".into(), data: json!({"sessionID": 4}) },
    ];
    let mut store = opened(&recording.seed(NOW));
    for beat in recording.beats(NOW) {
        store.apply(&beat.event);
    }
}
