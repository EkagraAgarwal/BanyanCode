//! Everything the views share: the live store, the open session, the playhead.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_channel::Receiver;
use banyan_client::api::{CreateSession, Delivery, Prompt, SessionQuery};
use banyan_client::store::{Session, Store};
use banyan_client::{Api, Change, Event, Id, Millis, StreamItem, demo, discovery, events, model::*, stress};
use gpui_kit::{AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};
use rustc_hash::FxHashMap;

/// Messages fetched per page. Older ones load when the user scrolls up.
const PAGE: u32 = 80;
const SESSIONS: u32 = 200;
/// Subagents whose steps load with their lead, newest first.
const SUBAGENTS: usize = 24;
/// Longest stretch spent on a burst of events before the window may draw and take input.
const TURN: Duration = Duration::from_millis(4);
const REST: Duration = Duration::from_millis(1);

pub enum Source {
    Demo,
    /// A made-up session as large as asked for, with every agent working at once.
    Stress(stress::Size),
    Service {
        directory: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Starting(SharedString),
    Live,
    Lost(SharedString),
    Failed(SharedString),
    Demo,
}

/// The main area beside the chat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Stage {
    #[default]
    Grove,
    Map,
    Fleet,
    Review,
    Terminal,
}

impl Stage {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::Grove, "Grove"),
        (Self::Map, "Code map"),
        (Self::Fleet, "Agents"),
        (Self::Review, "Review"),
        (Self::Terminal, "Terminal"),
    ];
}

/// What a view subscribes to. Ignore what you do not show.
#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    Store(Change),
    /// Another session is open.
    Active,
    /// The user picked out one agent (a limb, a card, a timeline row).
    Focus,
    Stage,
    Connection,
    /// The time machine moved, or went back to live.
    Playhead,
    /// Something failed that the user should read.
    Notice(SharedString),
    /// The chat input should take over this text.
    Ask(SharedString),
}

pub struct AppState {
    pub store: Store,
    pub api: Option<Api>,
    pub connection: Connection,
    /// The session whose tree and chat are open. Always a root.
    pub active: Option<Id>,
    /// The agent picked out inside the open tree, whose chat shows.
    pub focus: Option<Id>,
    pub stage: Stage,
    /// The moment being looked at, or None while following live.
    pub playhead: Option<Millis>,
    /// The project folder new sessions and tools run in.
    pub directory: String,
    pub demo: Option<Arc<demo::Seed>>,
    /// Picked in the composer for the next new session. None leaves the server's default.
    pub new_agent: Option<String>,
    pub new_model: Option<ModelRef>,
    /// Events applied since the start.
    pub events: u64,
    loading: HashSet<Id>,
    /// The connection to the service; dropping it disconnects.
    _link: Option<Task<()>>,
}

impl EventEmitter<Signal> for AppState {}

pub fn now() -> Millis {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64() * 1000.0
}

impl AppState {
    pub fn new(source: Source, cx: &mut Context<Self>) -> Self {
        let mut state = Self {
            store: Store::default(),
            api: None,
            connection: Connection::Starting("Starting".into()),
            active: None,
            focus: None,
            stage: Stage::Grove,
            playhead: None,
            directory: std::env::current_dir().map(|dir| dir.display().to_string()).unwrap_or_default(),
            demo: None,
            new_agent: None,
            new_model: None,
            events: 0,
            loading: HashSet::new(),
            _link: None,
        };
        match source {
            Source::Demo => {
                let at = now();
                state.start_with(demo::seed(at), cx);
                state.play(demo::script(at), cx);
            }
            Source::Stress(size) => {
                let at = now();
                state.start_with(stress::seed(size, at), cx);
                state.stream(stress::events(size, at), cx);
            }
            Source::Service { directory } => {
                if let Some(directory) = directory {
                    state.directory = directory;
                }
                state.connect(cx);
            }
        }
        state
    }

    /// Finds or starts the service and follows its events. Called again to retry.
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.connection = Connection::Starting("Looking for the BanyanCode service".into());
        self._link = Some(cx.spawn(async move |this, cx| connect(this, cx).await));
        cx.emit(Signal::Connection);
        cx.notify();
    }

    /// The moment views should draw: the playhead, or now.
    pub fn moment(&self) -> Millis {
        self.playhead.unwrap_or_else(now)
    }

    pub fn is_live(&self) -> bool {
        self.playhead.is_none()
    }

    /// The session whose transcript the chat shows.
    pub fn shown(&self) -> Option<&Id> {
        self.focus.as_ref().or(self.active.as_ref())
    }

    /// The open session and all its subagents, parents before children.
    pub fn family(&self) -> Vec<Id> {
        let Some(active) = &self.active else { return Vec::new() };
        let mut children: FxHashMap<&str, Vec<&Session>> = FxHashMap::default();
        for session in self.store.sessions.values() {
            if let Some(parent) = session.info.parent.as_deref() {
                children.entry(parent).or_default().push(session);
            }
        }
        let mut family = vec![active.clone()];
        let mut ix = 0;
        while ix < family.len() {
            // Taken out, so sessions that name each other as parent end the walk.
            let mut found = children.remove(&*family[ix]).unwrap_or_default();
            found.sort_by(|a, b| a.info.time.created.total_cmp(&b.info.time.created));
            family.extend(found.iter().map(|child| child.info.id.clone()).filter(|id| id != active));
            ix += 1;
        }
        family
    }

    pub fn open(&mut self, id: Id, cx: &mut Context<Self>) {
        let root = self.store.root_of(&id).map_or_else(|| id.clone(), |root| root.info.id.clone());
        self.focus = (root != id).then_some(id);
        if self.active.as_ref() != Some(&root) {
            self.active = Some(root.clone());
            self.playhead = None;
            let directory = self.store.session(&root).map(|session| session.info.location.directory.clone());
            if let Some(directory) = directory.filter(|directory| !directory.is_empty()) {
                self.enter(directory, cx);
            }
            self.load_family(root, cx);
        }
        if let Some(focus) = self.focus.clone() {
            self.load(focus, cx);
        }
        cx.emit(Signal::Active);
        cx.notify();
    }

    pub fn enter(&mut self, directory: String, cx: &mut Context<Self>) {
        if self.directory == directory {
            return;
        }
        self.directory = directory;
        if self.api.is_some() {
            self.load_folder(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.active = None;
        self.focus = None;
        self.playhead = None;
        cx.emit(Signal::Active);
        cx.notify();
    }

    pub fn focus_on(&mut self, id: Option<Id>, cx: &mut Context<Self>) {
        let next = id.filter(|id| Some(id) != self.active.as_ref());
        if self.focus == next {
            return;
        }
        if let Some(id) = &next {
            self.load(id.clone(), cx);
        }
        self.focus = next;
        cx.emit(Signal::Focus);
        cx.notify();
    }

    /// Mentions a file in the chat input, ready for a question about it.
    pub fn ask(&mut self, path: &str, cx: &mut Context<Self>) {
        cx.emit(Signal::Ask(format!("@{path} ").into()));
    }

    pub fn show(&mut self, stage: Stage, cx: &mut Context<Self>) {
        self.stage = stage;
        cx.emit(Signal::Stage);
        cx.notify();
    }

    pub fn seek(&mut self, to: Option<Millis>, cx: &mut Context<Self>) {
        if self.playhead == to {
            return;
        }
        self.playhead = to;
        cx.emit(Signal::Playhead);
        cx.notify();
    }

    pub fn notice(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        cx.emit(Signal::Notice(text.into()));
    }

    /// Runs one API call and reports a failure to the user. Results arrive as events.
    pub fn call<T, F>(&mut self, what: &'static str, cx: &mut Context<Self>, request: impl FnOnce(&Api) -> F)
    where
        T: 'static,
        F: Future<Output = Result<T, banyan_client::ApiError>> + 'static,
    {
        self.call_then(what, cx, request, |_, _, _| {});
    }

    /// Like [`Self::call`], and hands the answer back on the UI thread.
    pub fn call_then<T, F>(
        &mut self,
        what: &'static str,
        cx: &mut Context<Self>,
        request: impl FnOnce(&Api) -> F,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) where
        T: 'static,
        F: Future<Output = Result<T, banyan_client::ApiError>> + 'static,
    {
        let Some(api) = &self.api else {
            let reason = if self.demo.is_some() { "not available in the demo" } else { "the service is not connected" };
            return self.notice(format!("Could not {what}: {reason}."), cx);
        };
        let request = request(api);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(value) => then(state, value, cx),
                Err(error) => state.notice(format!("Could not {what}: {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Sends a message to the shown session, or starts a new one in the current folder.
    pub fn send(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        self.seek(None, cx);
        if self.demo.is_some() {
            if let Some(id) = self.shown().cloned() {
                self.play(demo::reply(&id, &prompt.text, now()), cx);
            }
            return;
        }
        if let Some(id) = self.shown().cloned() {
            return self.deliver(id, prompt, cx);
        }
        let create = CreateSession {
            directory: Some(self.directory.clone()),
            agent: self.new_agent.clone(),
            model: self.new_model.clone(),
            ..Default::default()
        };
        self.call_then(
            "start a session",
            cx,
            |api| api.create_session(create),
            |state, info, cx| {
                let id = info.id.clone();
                state.store.put_session(info);
                state.store.set_messages(&id, Vec::new(), None);
                state.open(id.clone(), cx);
                state.deliver(id, prompt, cx);
            },
        );
    }

    /// A known `/name` runs that command, everything else is a prompt.
    fn deliver(&mut self, id: Id, prompt: Prompt, cx: &mut Context<Self>) {
        let command = prompt.text.strip_prefix('/').and_then(|text| {
            let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
            self.store.commands.iter().any(|command| command.name == name).then(|| (name.to_owned(), rest.to_owned()))
        });
        match command {
            Some((name, text)) => self.call("run the command", cx, |api| api.run_command(&id, &name, &text)),
            None => self.call("send the message", cx, |api| api.prompt(&id, prompt)),
        }
    }

    pub fn interrupt(&mut self, id: &Id, cx: &mut Context<Self>) {
        self.call("stop the agent", cx, |api| api.interrupt(id));
    }

    /// Tells a running agent something before its next step.
    pub fn steer(&mut self, id: &Id, text: String, cx: &mut Context<Self>) {
        let prompt = Prompt { text, delivery: Some(Delivery::Steer), ..Default::default() };
        if self.demo.is_some() {
            return self.play(demo::reply(id, &prompt.text, now()), cx);
        }
        self.call("steer the agent", cx, |api| api.prompt(id, prompt));
    }

    pub fn load_older(&mut self, id: &Id, cx: &mut Context<Self>) {
        let Some(cursor) = self.store.transcript(id).and_then(|transcript| transcript.older.clone()) else { return };
        self.load_page("load older messages", id.clone(), Some(cursor), Store::prepend_messages, cx);
    }

    fn load(&mut self, id: Id, cx: &mut Context<Self>) {
        if self.demo.is_some() || self.store.transcript(&id).is_some_and(|known| known.loaded) {
            return;
        }
        self.reload(id, cx);
    }

    fn reload(&mut self, id: Id, cx: &mut Context<Self>) {
        self.load_page("load the session", id, None, Store::set_messages, cx);
    }

    fn load_page(
        &mut self,
        what: &'static str,
        id: Id,
        cursor: Option<String>,
        put: fn(&mut Store, &Id, Vec<Message>, Option<String>) -> Change,
        cx: &mut Context<Self>,
    ) {
        let Some(api) = &self.api else { return };
        if !self.loading.insert(id.clone()) {
            return;
        }
        let request = api.messages(&id, PAGE, cursor);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| {
                state.loading.remove(&id);
                match answer {
                    Ok(page) => {
                        let change = put(&mut state.store, &id, page.items, page.older);
                        cx.emit(Signal::Store(change));
                        cx.notify();
                    }
                    Err(error) => state.notice(format!("Could not {what}: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Loads a session with its subagents, so the whole tree has its leaves.
    fn load_family(&mut self, root: Id, cx: &mut Context<Self>) {
        self.load(root.clone(), cx);
        if self.api.is_none() {
            return;
        }
        let query = SessionQuery { parent: Some(Some(root.to_string())), limit: 100, ..Default::default() };
        self.call_then(
            "load its agents",
            cx,
            |api| api.sessions(query),
            |state, page, cx| {
                let mut children: Vec<_> = page.items.iter().map(|info| (info.time.created, info.id.clone())).collect();
                children.sort_by(|a, b| b.0.total_cmp(&a.0));
                let change = state.store.set_sessions(page.items);
                for (_, child) in children.into_iter().take(SUBAGENTS) {
                    state.load(child, cx);
                }
                cx.emit(Signal::Store(change));
                cx.notify();
            },
        );
    }

    pub fn apply(&mut self, event: &Event, cx: &mut Context<Self>) {
        let mut changes = Vec::new();
        self.absorb(event, &mut changes, cx);
        self.tell(&mut changes, cx);
    }

    /// Applies `first` and what waits behind it as one update, so views react to a burst once.
    fn take(&mut self, first: StreamItem, stream: &Receiver<StreamItem>, until: Instant, cx: &mut Context<Self>) {
        let mut changes = Vec::new();
        let mut next = Some(first);
        while let Some(item) = next {
            match item {
                StreamItem::Event(event) => {
                    self.absorb(&event, &mut changes, cx);
                    // A run that ends and starts again inside one update would never be told as finished.
                    if event.kind.starts_with("session.execution.") {
                        break;
                    }
                }
                StreamItem::Connected => {
                    self.tell(&mut changes, cx);
                    self.connection = Connection::Live;
                    cx.emit(Signal::Connection);
                    self.refresh(cx);
                    break;
                }
                StreamItem::Disconnected { reason } => {
                    self.tell(&mut changes, cx);
                    self.connection = Connection::Lost(reason.into());
                    cx.emit(Signal::Connection);
                    break;
                }
            }
            next = if Instant::now() < until { stream.try_recv().ok() } else { None };
        }
        self.tell(&mut changes, cx);
    }

    /// Folds one event into the store and notes what changed, each equal change once.
    fn absorb(&mut self, event: &Event, changes: &mut Vec<Change>, cx: &mut Context<Self>) {
        self.events += 1;
        let new = self.store.apply(event);
        if event.kind == "session.deleted" {
            self.tell(changes, cx);
            self.forget(event.str("sessionID").unwrap_or_default(), cx);
        }
        for change in new {
            let repeats = !matches!(change, Change::Rpc { .. }) && changes.iter().rev().any(|known| *known == change);
            if !repeats {
                changes.push(change);
            }
        }
    }

    fn tell(&mut self, changes: &mut Vec<Change>, cx: &mut Context<Self>) {
        // A subagent that starts while its lead is open belongs on the tree at once.
        if changes.contains(&Change::Sessions) {
            for id in self.family() {
                if self.demo.is_some() && self.store.transcript(&id).is_none() {
                    // Without a server, a new agent's transcript starts empty.
                    self.store.set_messages(&id, Vec::new(), None);
                }
                self.load(id, cx);
            }
        }
        for change in changes.drain(..) {
            cx.emit(Signal::Store(change));
        }
        cx.notify();
    }

    fn forget(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.active.as_deref() == Some(id) {
            return self.close(cx);
        }
        if self.focus.as_deref() == Some(id) {
            self.focus_on(None, cx);
        }
    }

    fn play(&mut self, beats: Vec<demo::Beat>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for beat in beats {
                if beat.after > 0 {
                    cx.background_executor().timer(Duration::from_millis(beat.after)).await;
                }
                if this.update(cx, |state, cx| state.apply(&beat.event, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Sends events through the same path as the service's, each at its own time.
    fn stream(&mut self, events: Vec<Event>, cx: &mut Context<Self>) {
        let (sender, stream) = async_channel::unbounded();
        self._link = Some(cx.spawn(async move |this, cx| follow(this, stream, cx).await));
        let timers = cx.background_executor().clone();
        let feed = async move {
            for event in events {
                let early = event.created - now();
                if early > 0.0 {
                    timers.timer(Duration::from_secs_f64(early / 1000.0)).await;
                }
                if sender.send(StreamItem::Event(event)).await.is_err() {
                    return;
                }
            }
        };
        cx.background_executor().spawn(feed).detach();
    }

    fn start_with(&mut self, seed: demo::Seed, cx: &mut Context<Self>) {
        self.store.set_sessions(seed.sessions.clone());
        for (id, messages) in &seed.messages {
            self.store.set_messages(id, messages.clone(), None);
        }
        self.store.projects = seed.projects.clone();
        self.store.agents = seed.agents.clone();
        self.store.models = seed.models.clone();
        self.store.providers = seed.providers.clone();
        self.store.commands = seed.commands.clone();
        self.store.limits = Some(seed.limits.clone());
        self.connection = Connection::Demo;
        let active = seed.active.clone();
        self.demo = Some(Arc::new(seed));
        self.open(active, cx);
    }

    /// Fetches everything that is not tied to one open session.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = SessionQuery { parent: Some(None), limit: SESSIONS, ..Default::default() };
        self.call_then(
            "list sessions",
            cx,
            |api| api.sessions(query),
            |state, page, cx| {
                let change = state.store.set_sessions(page.items);
                cx.emit(Signal::Store(change));
                state.call_then(
                    "see what is running",
                    cx,
                    |api| api.active_sessions(),
                    |state, active, cx| {
                        state.store.set_active(&active);
                        cx.emit(Signal::Store(Change::Sessions));
                        cx.notify();
                    },
                );
                cx.notify();
            },
        );
        self.call_then(
            "list projects",
            cx,
            |api| api.projects(),
            |state, projects, cx| {
                state.store.projects = projects;
                cx.emit(Signal::Store(Change::Catalog));
            },
        );
        self.load_folder(cx);
        let family = self.family();
        self.store.keep_transcripts(&family);
        for id in family {
            self.loading.remove(&id);
            self.reload(id, cx);
        }
        if let Some(root) = self.active.clone() {
            self.load_family(root, cx);
        }
    }

    fn load_folder(&mut self, cx: &mut Context<Self>) {
        self.fetch("list agents", Change::Catalog, cx, |api, dir| api.agents(dir), |store, _, it| store.agents = it);
        self.fetch("list models", Change::Catalog, cx, |api, dir| api.models(dir), |store, _, it| store.models = it);
        self.fetch(
            "list providers",
            Change::Catalog,
            cx,
            |api, dir| api.providers(dir),
            |store, _, it| store.providers = it,
        );
        self.fetch(
            "list commands",
            Change::Catalog,
            cx,
            |api, dir| api.commands(dir),
            |store, _, it| store.commands = it,
        );
        self.fetch(
            "read permissions",
            Change::Permissions,
            cx,
            |api, dir| api.permissions(dir),
            |store, dir, it| store.set_permissions(dir, it),
        );
        self.fetch(
            "read questions",
            Change::Forms,
            cx,
            |api, dir| api.forms(dir),
            |store, dir, it| store.set_forms(dir, it),
        );
        self.fetch(
            "read usage limits",
            Change::Catalog,
            cx,
            |api, dir| api.limits(dir),
            |store, _, it| store.limits = it,
        );
    }

    fn fetch<T, F>(
        &mut self,
        what: &'static str,
        change: Change,
        cx: &mut Context<Self>,
        request: impl FnOnce(&Api, &str) -> F,
        put: impl FnOnce(&mut Store, &str, T) + 'static,
    ) where
        T: 'static,
        F: Future<Output = Result<T, banyan_client::ApiError>> + 'static,
    {
        let dir = self.directory.clone();
        self.call_then(what, cx, |api| request(api, &dir), {
            let dir = dir.clone();
            move |state, answer, cx| {
                if state.directory != dir {
                    return;
                }
                put(&mut state.store, &dir, answer);
                cx.emit(Signal::Store(change));
            }
        });
    }
}

async fn connect(this: WeakEntity<AppState>, cx: &mut AsyncApp) {
    let (progress, steps) = async_channel::unbounded::<String>();
    let watcher = this.clone();
    let _progress = cx.spawn(async move |cx| {
        while let Ok(step) = steps.recv().await {
            let shown = watcher.update(cx, |state, cx| {
                state.connection = Connection::Starting(step.into());
                cx.emit(Signal::Connection);
                cx.notify();
            });
            if shown.is_err() {
                return;
            }
        }
    });
    let found = discovery::ensure(move |step| {
        let _ = progress.try_send(step.to_owned());
    })
    .await
    .and_then(Api::new);
    let api = match found {
        Ok(api) => api,
        Err(error) => {
            this.update(cx, |state, cx| {
                state.connection = Connection::Failed(error.to_string().into());
                cx.emit(Signal::Connection);
                cx.notify();
            })
            .ok();
            return;
        }
    };
    let stream = events::subscribe(api.clone());
    if this.update(cx, |state, _| state.api = Some(api)).is_err() {
        return;
    }
    follow(this, stream, cx).await;
}

/// Feeds the stream to the state in short turns until either of them is gone.
pub async fn follow(this: WeakEntity<AppState>, stream: Receiver<StreamItem>, cx: &mut AsyncApp) {
    while let Ok(item) = stream.recv().await {
        let until = Instant::now() + TURN;
        let mut next = Some(item);
        while let Some(item) = next {
            if this.update(cx, |state, cx| state.take(item, &stream, until, cx)).is_err() {
                return;
            }
            next = if Instant::now() < until { stream.try_recv().ok() } else { None };
        }
        // A full channel answers at once, and then nothing else on this thread would get a turn.
        if !stream.is_empty() {
            cx.background_executor().timer(REST).await;
        }
    }
}

#[cfg(all(test, feature = "driver"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::{AppContext, Entity, TestAppContext};
    use serde_json::json;

    use super::*;

    fn open(cx: &mut TestAppContext) -> (Entity<AppState>, Id, Rc<RefCell<Vec<Signal>>>) {
        let state = cx.update(|cx| cx.new(|cx| AppState::new(Source::Demo, cx)));
        let id = state.read_with(cx, |state, _| state.active.clone()).unwrap();
        let told = Rc::new(RefCell::new(Vec::new()));
        let list = told.clone();
        cx.update(|cx| cx.subscribe(&state, move |_, signal: &Signal, _| list.borrow_mut().push(signal.clone())))
            .detach();
        (state, id, told)
    }

    fn event(kind: &str, data: serde_json::Value) -> StreamItem {
        let (id, kind) = ("evt_1".into(), kind.into());
        StreamItem::Event(Event { id, kind, created: now(), data: Arc::new(data), location: None })
    }

    fn feed(state: &Entity<AppState>, items: Vec<StreamItem>, cx: &mut TestAppContext) -> usize {
        let (sender, stream) = async_channel::unbounded();
        items.into_iter().for_each(|item| sender.try_send(item).unwrap());
        let mut updates = 0;
        while let Ok(item) = stream.try_recv() {
            let until = Instant::now() + Duration::from_secs(60);
            state.update(cx, |state, cx| state.take(item, &stream, until, cx));
            updates += 1;
        }
        updates
    }

    #[gpui_kit::test]
    fn a_burst_is_told_once_and_keeps_every_plugin_event(cx: &mut TestAppContext) {
        let (state, id, told) = open(cx);
        let start = json!({ "sessionID": id, "assistantMessageID": "msg_x", "agent": "build" });
        let mut items =
            vec![event("session.step.started", start.clone()), event("session.text.started", start.clone())];
        for ix in 0..500 {
            let delta = json!({ "sessionID": id, "assistantMessageID": "msg_x", "ordinal": 0, "delta": "word " });
            items.push(event("session.text.delta", delta));
            if ix % 250 == 0 {
                items.push(event("rpc.guard", json!({ "same": true })));
            }
        }
        assert_eq!(feed(&state, items, cx), 1);
        let told = told.borrow();
        let count = |change: &Change| told.iter().filter(|one| **one == Signal::Store(change.clone())).count();
        assert_eq!(count(&Change::Message { session: id.clone(), message: "msg_x".into() }), 1);
        assert_eq!(count(&Change::Rpc { name: "guard".into(), data: Arc::new(json!({ "same": true })) }), 2);
        state.read_with(cx, |state, _| {
            let message = state.store.transcript(&id).and_then(|known| known.get("msg_x")).unwrap();
            let MessageBody::Assistant(assistant) = &message.body else { panic!("not an answer") };
            assert_eq!(assistant.content, [Part::Text { text: "word ".repeat(500) }]);
        });
    }

    #[gpui_kit::test]
    fn runs_and_dropped_connections_end_an_update(cx: &mut TestAppContext) {
        let (state, id, told) = open(cx);
        let run = |kind: &str| event(kind, json!({ "sessionID": id }));
        let items = vec![
            run("session.renamed"),
            run("session.execution.succeeded"),
            run("session.execution.started"),
            run("session.renamed"),
            StreamItem::Disconnected { reason: "gone".into() },
            run("session.renamed"),
        ];
        assert_eq!(feed(&state, items, cx), 4);
        let told = told.borrow();
        let lost = told.iter().position(|signal| *signal == Signal::Connection).unwrap();
        let session = Signal::Store(Change::Session(id.clone()));
        assert_eq!(told[..lost].iter().filter(|signal| **signal == session).count(), 3);
        assert_eq!(told[lost + 1..], [session]);
    }

    #[gpui_kit::test]
    fn deleting_the_open_session_closes_it_in_order(cx: &mut TestAppContext) {
        let (state, id, told) = open(cx);
        let named = |kind: &str| event(kind, json!({ "sessionID": id }));
        assert_eq!(feed(&state, vec![named("session.renamed"), named("session.deleted")], cx), 1);
        let expected = [Signal::Store(Change::Session(id.clone())), Signal::Active, Signal::Store(Change::Sessions)];
        assert_eq!(*told.borrow(), expected);
        state.read_with(cx, |state, _| assert_eq!(state.active, None));
    }

    #[gpui_kit::test]
    fn the_family_lists_every_subagent_once_even_in_a_loop(cx: &mut TestAppContext) {
        let (state, root, _) = open(cx);
        state.update(cx, |state, _| {
            let mut model = state.store.session(&root).unwrap().info.clone();
            state.store.sessions.clear();
            let mut put = |id: &str, parent: Option<&str>, created: f64| {
                (model.id, model.parent, model.time.created) = (id.into(), parent.map(Id::from), created);
                state.store.put_session(model.clone());
            };
            put("late", Some("lead"), 9.0);
            put("deep", Some("early"), 5.0);
            put("early", Some("lead"), 2.0);
            put("other", None, 1.0);
            put("lead", Some("deep"), 0.0);
            state.active = Some("lead".into());
            assert_eq!(state.family().iter().map(|id| &**id).collect::<Vec<_>>(), ["lead", "early", "late", "deep"]);
            state.active = None;
            assert!(state.family().is_empty());
        });
    }
}
