//! Exercises the whole client against a private test server, creating sessions and files.
//!
//! `BANYANCODE_SERVER_URL=http://127.0.0.1:29977 cargo run -p banyan-client --example live -- [scenario..]`
//!
//! It refuses any other port than 29977 and 29978, so it cannot touch a service in real use.
//! `BANYAN_LIVE_PROJECT` names the scratch project, `BANYANCODE_BIN` the server used for `reconnect`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail, ensure};
use banyan_client::api::{CreateSession, Delivery, DiffMode, Prompt, SessionQuery};
use banyan_client::events::subscribe;
use banyan_client::pty::{Pty, PtyEvent};
use banyan_client::{
    Api, Endpoint, Event, Id, Message, MessageBody, ModelRef, Part, PermissionReply, SessionInfo, Store, StreamItem,
    ToolState,
};
use futures::executor::block_on;
use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

type Outcome = anyhow::Result<String>;

struct Live {
    api: Api,
    dir: String,
    state: Arc<Mutex<State>>,
    failures: u32,
}

#[derive(Default)]
struct State {
    store: Store,
    events: Vec<Event>,
    connects: u32,
    drops: u32,
}

fn main() -> anyhow::Result<()> {
    let url = std::env::var("BANYANCODE_SERVER_URL").context("Set BANYANCODE_SERVER_URL to the test server.")?;
    let port = url.trim_end_matches('/').rsplit(':').next().unwrap_or_default();
    ensure!(matches!(port, "29977" | "29978"), "Only the test ports 29977 and 29978 are allowed.");
    let password = std::env::var("BANYANCODE_SERVER_PASSWORD").ok();
    let api = Api::new(Endpoint { url, username: "opencode".into(), password, version: None })?;
    let dir = std::env::var("BANYAN_LIVE_PROJECT").unwrap_or_else(|_| "D:/bc-target/live/project".into());
    let state = follow(&api);
    let mut live = Live { api, dir, state, failures: 0 };
    live.wait("the event stream", 10, |state| state.connects > 0)?;

    let wanted: Vec<String> = std::env::args().skip(1).collect();
    let run = |name: &str| wanted.is_empty() || wanted.iter().any(|arg| arg == name);
    for (name, scenario) in SCENARIOS {
        if run(name) {
            println!("== {name}");
            if let Err(error) = scenario(&mut live) {
                live.check(name, Err(error));
            }
        }
    }
    println!("{} failed", live.failures);
    if live.failures > 0 {
        std::process::exit(1);
    }
    Ok(())
}

type Scenario = fn(&mut Live) -> anyhow::Result<()>;

const SCENARIOS: [(&str, Scenario); 14] = [
    ("catalog", catalog),
    ("transcript", transcript),
    ("sessions", sessions),
    ("revert", revert),
    ("subagent", subagent),
    ("interrupt", interrupt),
    ("steer", steer),
    ("permission", permission),
    ("form", form),
    ("files", files),
    ("worktree", worktree),
    ("pty", pty),
    ("graph", graph),
    ("reconnect", reconnect),
];

fn follow(api: &Api) -> Arc<Mutex<State>> {
    let state = Arc::new(Mutex::new(State::default()));
    let shared = state.clone();
    let stream = subscribe(api.clone());
    std::thread::spawn(move || {
        while let Ok(item) = block_on(stream.recv()) {
            let mut state = shared.lock().expect("state lock");
            match item {
                StreamItem::Connected => state.connects += 1,
                StreamItem::Disconnected { .. } => state.drops += 1,
                StreamItem::Event(event) => {
                    state.store.apply(&event);
                    state.events.push(event);
                }
            }
        }
    });
    state
}

impl Live {
    fn check(&mut self, name: &str, outcome: Outcome) {
        match outcome {
            Ok(note) if note.is_empty() => println!("ok      {name}"),
            Ok(note) => println!("ok      {name}: {note}"),
            Err(error) => {
                self.failures += 1;
                println!("FAILED  {name}: {error:#}");
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("state lock")
    }

    fn wait(&self, what: &str, seconds: u64, done: impl Fn(&State) -> bool) -> anyhow::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while !done(&self.state()) {
            ensure!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    fn mark(&self) -> usize {
        self.state().events.len()
    }

    /// Waits for the run of `session` that started after `mark` to end, and says how.
    fn settled(&self, session: &str, mark: usize, seconds: u64) -> anyhow::Result<String> {
        self.wait("the run to end", seconds, |state| ended(state, mark, session).is_some())?;
        Ok(ended(&self.state(), mark, session).unwrap_or_default())
    }

    fn create(&self, title: &str) -> anyhow::Result<SessionInfo> {
        let input = CreateSession {
            title: Some(title.into()),
            model: Some(model()),
            directory: Some(self.dir.clone()),
            ..Default::default()
        };
        let info = block_on(self.api.create_session(input))?;
        self.state().store.set_messages(&info.id, Vec::new(), None);
        Ok(info)
    }

    fn ask(&self, session: &str, text: &str) -> anyhow::Result<usize> {
        let mark = self.mark();
        block_on(self.api.prompt(session, Prompt { text: text.into(), ..Default::default() }))?;
        Ok(mark)
    }

    fn messages(&self, session: &str) -> anyhow::Result<Vec<Message>> {
        Ok(block_on(self.api.messages(session, 200, None))?.items)
    }

    /// The server's JSON, for checking that the typed calls drop nothing.
    fn raw(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<Value> {
        let endpoint = self.api.endpoint().clone();
        let url = format!("{}{path}", endpoint.url.trim_end_matches('/'));
        let query: Vec<(String, String)> = query.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
        block_on(banyan_client::runtime::spawn(async move {
            let request = reqwest::Client::builder().no_proxy().build()?.get(url).query(&query);
            let response = request.basic_auth(endpoint.username, endpoint.password).send().await?;
            anyhow::Ok(response.error_for_status()?.json().await?)
        }))
    }

    /// Every entry of the raw list must decode, so nothing is skipped in silence.
    fn complete<T: DeserializeOwned>(&self, path: &str, decoded: usize) -> Outcome {
        let body = self.raw(path, &[("location[directory]", &self.dir), ("limit", "200")])?;
        let rows = body.get("data").unwrap_or(&body).as_array().context("not a list")?;
        for row in rows {
            serde_json::from_value::<T>(row.clone()).with_context(|| format!("cannot read {}", short(row)))?;
        }
        ensure!(decoded == rows.len(), "read {decoded} of {} entries", rows.len());
        Ok(format!("{decoded}"))
    }

    /// Compares the transcript built from events with the server's.
    fn compare(&mut self, session: &str) -> anyhow::Result<()> {
        // Trailing events such as usage may still be in flight.
        std::thread::sleep(Duration::from_millis(1500));
        let body = self.raw(&format!("/api/session/{session}/message"), &[("limit", "200"), ("order", "asc")])?;
        let rows = body.get("data").and_then(Value::as_array).context("no messages")?.clone();
        let unreadable: Vec<String> = rows
            .iter()
            .filter_map(|row| {
                let message = serde_json::from_value::<Message>(row.clone());
                match message {
                    Ok(message) if message.body == MessageBody::Unknown => Some(format!("unknown: {}", short(row))),
                    Ok(message) => unknown_parts(&message).then(|| format!("unknown part: {}", short(row))),
                    Err(error) => Some(format!("{error}: {}", short(row))),
                }
            })
            .collect();
        self.check("every message decodes", none(unreadable, format!("{} messages", rows.len())));

        let fetched = self.messages(session)?;
        let built =
            self.state().store.transcript(session).map(|transcript| transcript.messages.clone()).unwrap_or_default();
        let ids = |list: &[Message]| list.iter().map(|message| message.id.clone()).collect::<Vec<Id>>();
        let mut differences = Vec::new();
        if ids(&built) != ids(&fetched) {
            differences.push(format!("ids: events {:?} server {:?}", ids(&built), ids(&fetched)));
        }
        for server in &fetched {
            let Some(local) = built.iter().find(|message| message.id == server.id) else { continue };
            let (local, server_value) = (serde_json::to_value(local)?, serde_json::to_value(server)?);
            differ(&format!("{}", server.id), &local, &server_value, &mut differences);
        }
        self.check("store transcript matches the server", none(differences, String::new()));
        Ok(())
    }
}

/// How the first run of `session` to end after `mark` ended.
fn ended(state: &State, mark: usize, session: &str) -> Option<String> {
    let end = state.events[mark..].iter().find(|event| {
        event.str("sessionID") == Some(session)
            && event.kind.starts_with("session.execution.")
            && event.kind != "session.execution.started"
    })?;
    end.kind.rsplit('.').next().map(str::to_owned)
}

fn model() -> ModelRef {
    ModelRef { id: "muse-ember-1.1-free".into(), provider: "opencode".into(), variant: None }
}

fn short(value: &Value) -> String {
    value.to_string().chars().take(400).collect()
}

fn none(problems: Vec<String>, note: String) -> Outcome {
    if problems.is_empty() {
        return Ok(note);
    }
    Err(anyhow!("\n          {}", problems.join("\n          ")))
}

fn unknown_parts(message: &Message) -> bool {
    matches!(&message.body, MessageBody::Assistant(assistant) if assistant.content.contains(&Part::Unknown))
}

fn differ(path: &str, events: &Value, server: &Value, out: &mut Vec<String>) {
    match (events, server) {
        (Value::Object(a), Value::Object(b)) => {
            let mut keys: Vec<_> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                let null = Value::Null;
                differ(&format!("{path}.{key}"), a.get(key).unwrap_or(&null), b.get(key).unwrap_or(&null), out);
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (ix, (a, b)) in a.iter().zip(b).enumerate() {
                differ(&format!("{path}[{ix}]"), a, b, out);
            }
        }
        _ if events != server => out.push(format!("{path}: events {} server {}", short(events), short(server))),
        _ => {}
    }
}

fn tools(messages: &[Message]) -> Vec<(String, ToolState)> {
    messages
        .iter()
        .filter_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => Some(&assistant.content),
            _ => None,
        })
        .flatten()
        .filter_map(|part| match part {
            Part::Tool(tool) => Some((tool.name.clone(), tool.state.clone())),
            _ => None,
        })
        .collect()
}

fn catalog(live: &mut Live) -> anyhow::Result<()> {
    let (api, dir) = (live.api.clone(), live.dir.clone());
    let info = block_on(api.info())?;
    live.check("info", Ok(info.version));
    let agents = block_on(api.agents(&dir))?;
    let outcome = live.complete::<banyan_client::AgentInfo>("/api/agent", agents.len());
    live.check("agents", outcome);
    let models = block_on(api.models(&dir))?;
    let outcome = live.complete::<banyan_client::ModelInfo>("/api/model", models.len());
    live.check("models", outcome);
    let ember = models.iter().find(|known| known.id == model().id && known.provider == model().provider);
    live.check("the test model is listed", ember.context("missing").map(|found| format!("{}", found.limit.context)));
    let providers = block_on(api.providers(&dir))?;
    let outcome = live.complete::<banyan_client::ProviderInfo>("/api/provider", providers.len());
    live.check("providers", outcome);
    let commands = block_on(api.commands(&dir))?;
    let outcome = live.complete::<banyan_client::CommandInfo>("/api/command", commands.len());
    live.check("commands", outcome);
    let projects = block_on(api.projects())?;
    let outcome = live.complete::<banyan_client::Project>("/api/project", projects.len());
    live.check("projects", outcome);
    let limits = block_on(api.limits(&dir));
    live.check(
        "limits",
        limits.map(|limits| format!("go: {}", limits.and_then(|l| l.go).is_some())).map_err(Into::into),
    );
    let page = block_on(api.sessions(SessionQuery { limit: 200, ..Default::default() }))?;
    let outcome = live.complete::<SessionInfo>("/api/session", page.items.len());
    live.check("sessions", outcome);
    let paged = block_on(api.sessions(SessionQuery { limit: 1, ..Default::default() }))?;
    if let Some(cursor) = paged.older {
        let next = block_on(api.sessions(SessionQuery { limit: 1, cursor: Some(cursor), ..Default::default() }));
        live.check("sessions next page", next.map(|page| page.items.len().to_string()).map_err(Into::into));
    }
    let roots = SessionQuery { parent: Some(None), directory: Some(dir.clone()), ..Default::default() };
    let outcome = block_on(api.sessions(roots)).map(|page| page.items.len().to_string());
    live.check("root sessions of a directory", outcome.map_err(Into::into));
    let search = SessionQuery { search: Some("live".into()), ..Default::default() };
    let outcome = block_on(api.sessions(search)).map(|page| page.items.len().to_string());
    live.check("session search", outcome.map_err(Into::into));
    for mode in [DiffMode::Branch, DiffMode::Committed] {
        let diffs = block_on(api.vcs_diff(&dir, mode, None));
        live.check(&format!("vcs diff {mode:?}"), diffs.map(|d| format!("{} files", d.len())).map_err(Into::into));
    }
    let branch = block_on(api.vcs_branch(&dir));
    live.check("vcs branch", branch.map(|branch| format!("{branch:?}")).map_err(Into::into));
    let active = block_on(api.active_sessions());
    live.check("active sessions", active.map(|list| list.len().to_string()).map_err(Into::into));
    let stats = block_on(api.session_stats());
    live.check("session stats", stats.map(|value| short(&value).chars().take(80).collect()).map_err(Into::into));
    Ok(())
}

fn transcript(live: &mut Live) -> anyhow::Result<()> {
    let session = live.create("live transcript")?;
    let made = session.title.as_deref() == Some("live transcript") && session.model == Some(model());
    live.check("create a session", made.then(String::new).context(format!("{session:?}")));
    let id = session.id.clone();
    let _ = std::fs::remove_file(Path::new(&live.dir).join("hello.txt"));
    std::fs::write(Path::new(&live.dir).join("notes.txt"), "alpha\nbeta\n")?;
    let mark = live.ask(
        &id,
        "Read notes.txt, then write a new file hello.txt containing hi, then read missing-file.txt. Then say done.",
    )?;
    let end = live.settled(&id, mark, 180)?;
    live.check("prompt runs to the end", ok_if(end == "succeeded", end));
    live.compare(&id)?;
    let used = tools(&live.messages(&id)?);
    live.check("tools ran", ok_if(!used.is_empty(), format!("{:?}", used.iter().map(|t| &t.0).collect::<Vec<_>>())));

    let server = block_on(live.api.session(&id))?;
    let local = live.state().store.session(&id).map(|session| session.info.clone()).context("not in the store")?;
    let mut differences = Vec::new();
    let (mut a, mut b) = (serde_json::to_value(&local)?, serde_json::to_value(&server)?);
    // Event times are the event's, the row's are the database's.
    for value in [&mut a, &mut b] {
        value.as_object_mut().context("not an object")?.remove("time");
    }
    differ("session", &a, &b, &mut differences);
    live.check("store session matches the server", none(differences, String::new()));

    let diffs = block_on(live.api.session_diff(&id, None, None, Some(3)))?;
    let found = diffs.iter().any(|diff| diff.file.ends_with("hello.txt") && diff.additions > 0);
    live.check("session diff", ok_if(found, format!("{diffs:?}")));
    let diffs = block_on(live.api.vcs_diff(&live.dir, DiffMode::Working, Some(3)))?;
    let found = diffs.iter().any(|diff| diff.file.ends_with("hello.txt"));
    live.check("vcs diff", ok_if(found, format!("{} files", diffs.len())));
    let status = block_on(live.api.vcs_status(&live.dir))?;
    live.check("vcs status", ok_if(!status.is_empty(), format!("{} files", status.len())));
    let viewed = block_on(live.api.mark_viewed(&id, server.time.idle.unwrap_or_default()));
    live.check("mark viewed", viewed.map(|()| String::new()).map_err(Into::into));
    Ok(())
}

fn ok_if(condition: bool, note: String) -> Outcome {
    if condition { Ok(note) } else { Err(anyhow!(note)) }
}

fn sessions(live: &mut Live) -> anyhow::Result<()> {
    let session = live.create("live sessions")?;
    let id = session.id.clone();
    let title = |live: &Live| live.state().store.session(&id).and_then(|s| s.info.title.clone());
    block_on(live.api.rename_session(&id, "live renamed"))?;
    let renamed = live.wait("the rename event", 10, |_| true).and_then(|()| {
        std::thread::sleep(Duration::from_millis(500));
        ok_if(title(live).as_deref() == Some("live renamed"), format!("{:?}", title(live)))
    });
    live.check("rename", renamed);
    for archived in [true, false] {
        block_on(live.api.archive_session(&id, archived))?;
        std::thread::sleep(Duration::from_millis(500));
        let stored = live.state().store.session(&id).is_some_and(|s| s.info.time.archived.is_some());
        let query = SessionQuery { archived, limit: 200, ..Default::default() };
        let listed = block_on(live.api.sessions(query))?.items.iter().any(|s| s.id == id);
        let name = if archived { "archive" } else { "unarchive" };
        live.check(name, ok_if(stored == archived && listed, format!("store {stored}, listed {listed}")));
    }
    block_on(live.api.switch_agent(&id, "plan"))?;
    block_on(live.api.switch_model(&id, model()))?;
    live.compare(&id)?;
    block_on(live.api.run_shell(&id, "echo from-shell"))?;
    live.wait("the shell to end", 30, |state| state.events.iter().any(|e| e.kind == "session.shell.ended"))?;
    live.compare(&id)?;
    block_on(live.api.remove_session(&id))?;
    std::thread::sleep(Duration::from_millis(500));
    let gone = live.state().store.session(&id).is_none();
    live.check("remove", ok_if(gone, format!("gone from the store: {gone}")));
    Ok(())
}

fn revert(live: &mut Live) -> anyhow::Result<()> {
    let session = live.create("live revert")?;
    let id = session.id.clone();
    let file = Path::new(&live.dir).join("revert.txt");
    let _ = std::fs::remove_file(&file);
    let mark = live.ask(&id, "Write a file revert.txt containing one. Then say done.")?;
    live.settled(&id, mark, 120)?;
    ensure!(file.exists(), "the model did not write revert.txt");
    let first = live.messages(&id)?.into_iter().find(|m| matches!(m.body, MessageBody::User { .. }));
    let first = first.context("no user message")?.id;

    let fork = block_on(live.api.fork_session(&id, None))?;
    let copied = live.messages(&fork.id)?.len();
    live.check("fork", ok_if(copied > 1, format!("{copied} messages")));
    std::thread::sleep(Duration::from_millis(500));
    let stored = live.state().store.session(&fork.id).map(|s| s.info.clone());
    let same = stored.as_ref().is_some_and(|s| s.parent == fork.parent);
    live.check("fork event", ok_if(same, format!("store {stored:?} server parent {:?}", fork.parent)));

    let staged = block_on(live.api.stage_revert(&id, &first, true))?;
    live.check("stage revert", ok_if(staged.message == *first, format!("{} files", staged.files.len())));
    live.check("stage restores files", ok_if(!file.exists(), "revert.txt".into()));
    std::thread::sleep(Duration::from_millis(500));
    let stored = live.state().store.session(&id).and_then(|s| s.info.revert.clone());
    live.check("staged revert in the store", ok_if(stored.as_ref() == Some(&staged), format!("{stored:?}")));
    block_on(live.api.clear_revert(&id))?;
    live.check("clear revert restores files", ok_if(file.exists(), "revert.txt".into()));
    block_on(live.api.stage_revert(&id, &first, true))?;
    block_on(live.api.commit_revert(&id))?;
    live.check("commit revert keeps files reverted", ok_if(!file.exists(), "revert.txt".into()));
    live.compare(&id)?;
    Ok(())
}

fn subagent(live: &mut Live) -> anyhow::Result<()> {
    let session = live.create("live subagent")?;
    let id = session.id.clone();
    let mark = live.ask(
        &id,
        "Start one general subagent in the background whose task is: run the shell command `sleep 40`. Then say done.",
    )?;
    live.wait("a child session", 90, |state| !state.store.children(&id).is_empty())?;
    let child = live.state().store.children(&id)[0].info.id.clone();
    live.check("child in the store", Ok(child.to_string()));
    let query = SessionQuery { parent: Some(Some(id.to_string())), ..Default::default() };
    let listed = block_on(live.api.sessions(query))?.items;
    live.check("child listed by parent", ok_if(listed.iter().any(|s| s.id == child), format!("{}", listed.len())));
    live.wait("the child's tool", 90, |state| running_tool(state, mark, &child))?;
    let roots = block_on(live.api.mesh_status(&live.dir, Some(id.clone())))?;
    let running = roots.iter().flat_map(|root| &root.children).any(|node| *node.session == *child);
    live.check("mesh status", ok_if(running, format!("{roots:?}")));

    let steer = block_on(live.api.mesh_steer(&live.dir, &id, &child, "Also say kiwi."));
    live.check("mesh steer", steer.map(|()| String::new()).map_err(Into::into));
    let inbox = block_on(live.api.inbox(&child))?;
    live.check(
        "steer reaches the child",
        ok_if(inbox.iter().any(|item| item.text().contains("kiwi")), format!("{inbox:?}")),
    );
    block_on(live.api.mesh_kill(&live.dir, &id, &child, "test"))?;
    let end = live.settled(&child, mark, 30);
    live.check("mesh kill stops the child", end.and_then(|end| ok_if(end == "interrupted", end)));
    // The parent is told about the child and may run again.
    std::thread::sleep(Duration::from_secs(3));
    block_on(live.api.interrupt(&id))?;
    live.wait("the parent to stop", 60, |state| state.store.session(&id).is_some_and(|s| !s.run.is_live()))?;
    live.compare(&id)?;
    Ok(())
}

fn running_tool(state: &State, mark: usize, session: &str) -> bool {
    state.events[mark..].iter().any(|e| e.kind == "session.tool.called" && e.str("sessionID") == Some(session))
}

fn interrupt(live: &mut Live) -> anyhow::Result<()> {
    let session = live.create("live interrupt")?;
    let id = session.id.clone();
    let mark = live.ask(&id, "Run the shell command `sleep 30` and then say done.")?;
    live.wait("the tool", 60, |state| running_tool(state, mark, &id))?;
    let active = block_on(live.api.active_sessions())?;
    live.check("active while running", ok_if(active.iter().any(|a| **a == *id), format!("{active:?}")));
    block_on(live.api.interrupt(&id))?;
    let end = live.settled(&id, mark, 30)?;
    live.check("interrupt", ok_if(end == "interrupted", end));
    live.compare(&id)?;
    Ok(())
}

fn steer(live: &mut Live) -> anyhow::Result<()> {
    let session = live.create("live steer")?;
    let id = session.id.clone();
    let mark = live.ask(&id, "Run the shell command `sleep 8` and then say done.")?;
    live.wait("the tool", 60, |state| running_tool(state, mark, &id))?;
    let queued = Prompt { text: "never sent".into(), delivery: Some(Delivery::Queue), ..Default::default() };
    let queued = block_on(live.api.prompt(&id, queued))?;
    let steered = Prompt { text: "Also say banana.".into(), delivery: Some(Delivery::Steer), ..Default::default() };
    block_on(live.api.prompt(&id, steered))?;
    std::thread::sleep(Duration::from_millis(500));
    let server = block_on(live.api.inbox(&id))?;
    let local = live.state().store.inbox.get(&id).cloned().unwrap_or_default();
    live.check("inbox from events", ok_if(local == server, format!("events {local:?} server {server:?}")));
    block_on(live.api.set_delivery(&id, &queued.id, Delivery::Steer))?;
    block_on(live.api.set_delivery(&id, &queued.id, Delivery::Queue))?;
    block_on(live.api.cancel_inbox(&id, &queued.id))?;
    std::thread::sleep(Duration::from_millis(500));
    let left = live.state().store.inbox.get(&id).map_or(0, Vec::len);
    live.check("cancel a queued prompt", ok_if(left == 1, format!("{left} left")));
    let end = live.settled(&id, mark, 120)?;
    live.check("steer while running", ok_if(end == "succeeded", end));
    live.compare(&id)?;
    Ok(())
}

fn permission(live: &mut Live) -> anyhow::Result<()> {
    std::fs::write(Path::new(&live.dir).join("secret.env"), "COLOR=blue\n")?;
    for reply in [PermissionReply::Once, PermissionReply::Reject] {
        let session = live.create("live permission")?;
        let id = session.id.clone();
        let mark = live.ask(&id, "Use the read tool on secret.env and tell me the COLOR.")?;
        live.wait("a permission request", 90, |state| state.store.permissions.iter().any(|p| p.session == id))?;
        let local = live.state().store.permissions.iter().find(|p| p.session == id).cloned().context("gone")?;
        let listed = block_on(live.api.permissions(&live.dir))?;
        let server = listed.iter().find(|p| p.id == local.id);
        live.check("permission request", ok_if(server == Some(&local), format!("events {local:?} server {server:?}")));
        block_on(live.api.reply_permission(&id, &local.id, reply, None))?;
        let end = live.settled(&id, mark, 90)?;
        let left = live.state().store.permissions.iter().any(|p| p.session == id);
        live.check(&format!("reply {reply:?}"), ok_if(!left, format!("run {end}, still pending {left}")));
        live.compare(&id)?;
    }
    Ok(())
}

fn form(live: &mut Live) -> anyhow::Result<()> {
    let session = live.create("live form")?;
    let id = session.id.clone();
    let mark = live.ask(&id, "Call the question tool once: red or blue? Then reply with the answer only.")?;
    live.wait("a form", 90, |state| state.store.forms.iter().any(|form| form.session == id))?;
    let mut first = true;
    // A model may ask again, so answer until the run ends.
    let end = loop {
        let waiting = |state: &State| state.store.forms.iter().find(|form| form.session == id).cloned();
        live.wait("a form or the end", 90, |state| waiting(state).is_some() || ended(state, mark, &id).is_some())?;
        let Some(local) = waiting(&live.state()) else { break live.settled(&id, mark, 1)? };
        if std::mem::take(&mut first) {
            let listed = block_on(live.api.forms(&live.dir))?;
            let server = listed.iter().find(|form| form.id == local.id);
            live.check("question form", ok_if(server == Some(&local), format!("events {local:?} server {server:?}")));
        }
        let answers: IndexMap<String, Value> = local
            .fields
            .iter()
            .map(|field| {
                let pick = field.options.first().map_or("red", |option| option.value.as_str());
                let value = if field.kind == "multiselect" { json!([pick]) } else { json!(pick) };
                (field.key.clone(), value)
            })
            .collect();
        block_on(live.api.reply_form(&id, &local.id, answers))?;
        live.wait("the answered form to close", 10, |state| state.store.forms.iter().all(|form| form.id != local.id))?;
    };
    live.check("answer the form", ok_if(end == "succeeded", format!("run {end}")));
    live.compare(&id)?;

    let mark = live.ask(&id, "Call the question tool once more: tea or coffee?")?;
    live.wait("a second form", 90, |state| state.store.forms.iter().any(|form| form.session == id))?;
    let form = live.state().store.forms.iter().find(|form| form.session == id).cloned().context("gone")?;
    block_on(live.api.cancel_form(&id, &form.id))?;
    live.wait("the cancel event", 10, |state| state.store.forms.iter().all(|known| known.id != form.id))?;
    live.check("cancel a form", Ok(String::new()));
    block_on(live.api.interrupt(&id))?;
    live.settled(&id, mark, 30)?;
    Ok(())
}

fn files(live: &mut Live) -> anyhow::Result<()> {
    let (api, dir) = (live.api.clone(), live.dir.clone());
    std::fs::create_dir_all(Path::new(&dir).join("sub dir"))?;
    std::fs::write(Path::new(&dir).join("sub dir/a #b.txt"), "content\n")?;
    std::fs::write(Path::new(&dir).join("notes.txt"), "alpha\nbeta\n")?;
    let listed = block_on(api.fs_list(&dir, ""))?;
    live.check("fs list", ok_if(!listed.is_empty(), format!("{}", listed.len())));
    let inside = block_on(api.fs_list(&dir, "sub dir"))?;
    live.check("fs list a folder", ok_if(!inside.is_empty(), format!("{inside:?}")));
    // The server indexes new files a moment after they appear.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut found = block_on(api.fs_find(&dir, "notes", 10))?;
    while found.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(1));
        found = block_on(api.fs_find(&dir, "notes", 10))?;
    }
    live.check("fs find", ok_if(found.iter().any(|f| f.path.contains("notes")), format!("{found:?}")));
    let text = block_on(api.fs_read(&dir, "sub dir/a #b.txt"));
    live.check("fs read", text.map_err(Into::into).and_then(|t| ok_if(t == "content\n", format!("{t:?}"))));
    let missing = block_on(api.fs_read(&dir, "nope.txt"));
    live.check(
        "fs read of a missing file fails",
        match missing {
            Err(error) => Ok(format!("{:?} {error}", error.status)),
            Ok(text) => Err(anyhow!("read {text:?}")),
        },
    );
    Ok(())
}

fn worktree(live: &mut Live) -> anyhow::Result<()> {
    let project = live.create("live worktree")?.project;
    let name = format!("live-{}", std::process::id());
    let directory = block_on(live.api.create_worktree(&project, Some(name), None))?;
    live.check("worktree create", ok_if(Path::new(&directory).is_dir(), directory.clone()));
    let listed = block_on(live.api.worktrees(&project))?;
    live.check("worktree list", ok_if(listed.contains(&directory), format!("{listed:?}")));
    block_on(live.api.remove_worktree(&project, &directory, true))?;
    let listed = block_on(live.api.worktrees(&project))?;
    live.check("worktree remove", ok_if(!listed.contains(&directory), directory));
    Ok(())
}

/// Collects terminal output until `done` or the deadline, answering the cursor query of Windows shells.
fn read_pty(pty: &Pty, output: &mut Vec<u8>, done: impl Fn(&str) -> bool) -> Option<PtyEvent> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && !done(&String::from_utf8_lossy(output)) {
        match pty.output.try_recv() {
            Ok(PtyEvent::Data(bytes)) => {
                if bytes.windows(4).any(|window| window == b"\x1b[6n") {
                    pty.write(b"\x1b[1;1R".to_vec());
                }
                output.extend(bytes);
            }
            Ok(end) => return Some(end),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    None
}

fn pty(live: &mut Live) -> anyhow::Result<()> {
    let pty = block_on(Pty::open(&live.api, live.dir.clone(), 80, 24))?;
    let mut output = Vec::new();
    pty.write(b"echo hel\"\"lo\r".to_vec());
    read_pty(&pty, &mut output, |text| text.contains("hello") || text.matches("hel").count() >= 2);
    live.check("pty write and read", ok_if(output.len() > 4, format!("{} bytes", output.len())));
    pty.resize(120, 40);
    pty.write(b"exit 3\r".to_vec());
    let end = read_pty(&pty, &mut output, |_| false);
    live.check("pty exit code", ok_if(end == Some(PtyEvent::Exited(Some(3))), format!("{end:?}")));
    block_on(pty.close());
    live.check("pty close", Ok(String::new()));

    let args = ["/c", "echo", "one-shot"].map(String::from).to_vec();
    let command = Pty::open_command(&live.api, live.dir.clone(), "cmd.exe".into(), args, 80, 24);
    let pty = block_on(command)?;
    let mut output = Vec::new();
    let end = read_pty(&pty, &mut output, |_| false);
    live.check("pty command", ok_if(matches!(end, Some(PtyEvent::Exited(_))), format!("{end:?}")));
    block_on(pty.close());
    let left = live.raw("/api/pty", &[("location[directory]", &live.dir)])?;
    let left = left.get("data").and_then(Value::as_array).map_or(0, Vec::len);
    live.check("no terminals left behind", ok_if(left == 0, format!("{left}")));
    Ok(())
}

fn graph(live: &mut Live) -> anyhow::Result<()> {
    let (api, dir) = (live.api.clone(), live.dir.clone());
    std::fs::write(
        Path::new(&dir).join("math.ts"),
        "export function add(a: number, b: number) { return a + b }\n\
         export function twice(a: number) { return add(a, a) }\n",
    )?;
    std::fs::write(Path::new(&dir).join("math.test.ts"), "import { twice } from \"./math\"\ntwice(2)\n")?;
    live.check("graph build", block_on(api.graph_build(&dir)).map(|()| String::new()).map_err(Into::into));
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut nodes = block_on(api.graph_nodes(&dir, 6000))?;
    while !nodes.iter().any(|node| node.name == "twice") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(2));
        nodes = block_on(api.graph_nodes(&dir, 6000))?;
    }
    let status = block_on(api.graph_status(&dir));
    live.check("graph status", status.map(|s| short(&s).chars().take(200).collect()).map_err(Into::into));
    let files = block_on(api.graph_files(&dir))?;
    live.check("graph files", ok_if(!files.is_empty(), format!("{}", files.len())));
    live.check("graph nodes", ok_if(nodes.iter().any(|n| n.name == "twice"), format!("{}", nodes.len())));
    let one = block_on(api.graph_nodes(&dir, 1))?;
    live.check("graph node limit", ok_if(one.len() == 1, format!("{}", one.len())));
    let edges = block_on(api.graph_edges(&dir, 6000))?;
    live.check("graph edges", ok_if(!edges.is_empty(), format!("{}", edges.len())));
    let blast = block_on(api.blast_radius(&dir, "add"));
    live.check("blast radius", blast.map_err(Into::into).and_then(|b| ok_if(b.resolved, format!("{b:?}"))));
    let impact = block_on(api.impact(&dir, "math.ts"));
    live.check("impact", impact.map(|v| short(&v).chars().take(160).collect()).map_err(Into::into));
    for (name, result) in [
        ("verify typecheck", block_on(api.verify_typecheck(&dir))),
        ("verify test", block_on(api.verify_test(&dir, "math.test.ts"))),
        ("verify lint", block_on(api.verify_lint(&dir))),
    ] {
        let outcome = result.map_err(anyhow::Error::from);
        live.check(name, outcome.map(|r| format!("{} {}", r.status, short(&r.summary))));
    }
    Ok(())
}

/// A second server of our own, killed when dropped.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn binary() -> anyhow::Result<PathBuf> {
    if let Some(path) = std::env::var_os("BANYANCODE_BIN") {
        return Ok(path.into());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .flat_map(|dir| [dir.join("node_modules/banyancode/bin/banyancode.exe"), dir.join("banyancode.exe")])
        .find(|path| path.is_file())
        .context("set BANYANCODE_BIN to the banyancode program")
}

fn serve(home: &Path) -> anyhow::Result<Server> {
    let child = Command::new(binary()?)
        .args(["serve", "--port", "29978", "--hostname", "127.0.0.1"])
        .envs(
            ["data", "state", "config", "cache"]
                .map(|kind| (format!("XDG_{}_HOME", kind.to_uppercase()), home.join(kind))),
        )
        .env("BANYANCODE_PROJECT_DB_DIR", home.join("projdb"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(Server(child))
}

fn reconnect(live: &mut Live) -> anyhow::Result<()> {
    let home = PathBuf::from("D:/bc-target/live2");
    let endpoint = Endpoint { url: "http://127.0.0.1:29978".into(), ..live.api.endpoint().clone() };
    let api = Api::new(endpoint)?;
    if block_on(api.info()).is_ok() {
        bail!("something already listens on port 29978");
    }
    let server = serve(&home)?;
    let state = follow(&api);
    let other = Live { api, dir: live.dir.clone(), state, failures: 0 };
    other.wait("the first connection", 60, |state| state.connects == 1)?;
    drop(server);
    other.wait("the disconnect", 60, |state| state.drops == 1)?;
    live.check("notices the server leaving", Ok(String::new()));
    std::thread::sleep(Duration::from_secs(3));
    let _server = serve(&home)?;
    other.wait("the reconnection", 60, |state| state.connects == 2)?;
    let session = other.create("live reconnect")?;
    other.wait("an event after reconnecting", 20, |state| state.store.session(&session.id).is_some())?;
    let drops = other.state().drops;
    live.check("reconnects and keeps receiving", ok_if(drops == 1, format!("{drops} disconnect reports")));
    block_on(other.api.remove_session(&session.id))?;
    Ok(())
}
