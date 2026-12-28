//! Everything the views share: the live store, the open session, the playhead.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use banyan_client::api::{CreateSession, Delivery, Prompt, SessionQuery};
use banyan_client::{Api, Change, Event, Id, Millis, StreamItem, demo, discovery, events, model::*, store::Store};
use gpui_kit::{AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};

/// Messages fetched per page. Older ones load when the user scrolls up.
const PAGE: u32 = 80;
const SESSIONS: u32 = 200;
/// Subagents whose steps load with their lead, newest first.
const SUBAGENTS: usize = 24;

pub enum Source {
    Demo,
    Service { directory: Option<String> },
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

/// How far something the app asked the service for has come.
#[derive(Clone, Debug, PartialEq)]
pub enum Load {
    Waiting,
    Ready,
    /// With the reason in words.
    Failed(SharedString),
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
    loading: HashSet<Id>,
    /// Sessions whose messages did not load, with the reason.
    failed: HashMap<Id, SharedString>,
    list: Load,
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
            loading: HashSet::new(),
            failed: HashMap::new(),
            list: Load::Waiting,
            _link: None,
        };
        match source {
            Source::Demo => state.start_demo(cx),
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

    /// The session list. It stays ready once it has been here, also while the connection is away.
    pub fn list_load(&self) -> Load {
        if self.demo.is_some() { Load::Ready } else { self.list.clone() }
    }

    /// The messages of the shown session. A session that is truly empty is ready.
    pub fn chat_load(&self) -> Load {
        let Some(id) = self.shown().filter(|_| self.demo.is_none()) else { return Load::Ready };
        if self.store.transcript(id).is_some_and(|known| known.loaded || !known.messages.is_empty()) {
            return Load::Ready;
        }
        self.failed.get(id).map_or(Load::Waiting, |reason| Load::Failed(reason.clone()))
    }

    /// Asks again for whatever did not load.
    pub fn load_again(&mut self, cx: &mut Context<Self>) {
        if matches!(self.list, Load::Failed(_)) {
            self.list = Load::Waiting;
            self.refresh(cx);
        }
        if let Some(id) = self.shown().cloned() {
            self.load(id, cx);
        }
        cx.notify();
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
        let mut family: Vec<Id> = self.active.iter().cloned().collect();
        let mut ix = 0;
        while ix < family.len() {
            let children: Vec<Id> =
                self.store.children(&family[ix]).iter().map(|child| child.info.id.clone()).collect();
            family.extend(children.into_iter().filter(|child| !family.contains(child)).collect::<Vec<_>>());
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
            if let Some(session) = self.store.session(&root)
                && !session.info.location.directory.is_empty()
            {
                self.directory = session.info.location.directory.clone();
            }
            self.load_family(root, cx);
        }
        cx.emit(Signal::Active);
        cx.notify();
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
        self.call_or(what, cx, request, then, |_, _, _| {});
    }

    /// Like [`Self::call_then`], and undoes something when the call fails.
    pub fn call_or<T, F>(
        &mut self,
        what: &'static str,
        cx: &mut Context<Self>,
        request: impl FnOnce(&Api) -> F,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        failed: impl FnOnce(&mut Self, SharedString, &mut Context<Self>) + 'static,
    ) where
        T: 'static,
        F: Future<Output = Result<T, banyan_client::ApiError>> + 'static,
    {
        let Some(api) = &self.api else {
            let reason = if self.demo.is_some() { "not available in the demo" } else { "the service is not connected" };
            self.notice(format!("Could not {what}: {reason}."), cx);
            return failed(self, reason.into(), cx);
        };
        let request = request(api);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(value) => then(state, value, cx),
                Err(error) => {
                    state.notice(format!("Could not {what}: {error}"), cx);
                    failed(state, error.to_string().into(), cx);
                }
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
        let unsent = prompt.text.clone();
        self.call_or(
            "start a session",
            cx,
            |api| api.create_session(create),
            |state, info, cx| {
                let id = info.id.clone();
                state.store.put_session(info);
                state.open(id.clone(), cx);
                state.deliver(id, prompt, cx);
            },
            |_, _, cx| cx.emit(Signal::Ask(unsent.into())),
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
            None => {
                let unsent = prompt.text.clone();
                self.call_or(
                    "send the message",
                    cx,
                    |api| api.prompt(&id, prompt),
                    |_, _, _| {},
                    // The chat input emptied itself, so the words would be gone.
                    |_, _, cx| cx.emit(Signal::Ask(unsent.into())),
                );
            }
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
        if !self.loading.insert(id.clone()) {
            return;
        }
        let session = id.clone();
        self.call_then(
            "load older messages",
            cx,
            |api| api.messages(id, PAGE, Some(cursor)),
            move |state, page, cx| {
                state.loading.remove(&session);
                let change = state.store.prepend_messages(&session, page.items, page.older);
                cx.emit(Signal::Store(change));
            },
        );
    }

    fn load(&mut self, id: Id, cx: &mut Context<Self>) {
        if self.demo.is_some() || self.store.transcript(&id).is_some_and(|known| known.loaded) {
            return;
        }
        self.reload(id, cx);
    }

    fn reload(&mut self, id: Id, cx: &mut Context<Self>) {
        if self.api.is_none() || !self.loading.insert(id.clone()) {
            return;
        }
        self.failed.remove(&id);
        let (session, stuck) = (id.clone(), id.clone());
        self.call_or(
            "load the session",
            cx,
            |api| api.messages(&id, PAGE, None),
            move |state, page, cx| {
                state.loading.remove(&session);
                let change = state.store.set_messages(&session, page.items, page.older);
                cx.emit(Signal::Store(change));
                cx.notify();
            },
            move |state, reason, cx| {
                state.loading.remove(&stuck);
                state.failed.insert(stuck, reason);
                cx.notify();
            },
        );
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
        let changes = self.store.apply(event);
        for change in changes {
            // A subagent that starts while its lead is open belongs on the tree at once.
            if change == Change::Sessions {
                for id in self.family() {
                    self.load(id, cx);
                }
            }
            cx.emit(Signal::Store(change));
        }
        cx.notify();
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

    fn start_demo(&mut self, cx: &mut Context<Self>) {
        let at = now();
        let seed = demo::seed(at);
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
        self.play(demo::script(at), cx);
    }

    /// Fetches everything that is not tied to one open session.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = SessionQuery { parent: Some(None), limit: SESSIONS, ..Default::default() };
        self.call_or(
            "list sessions",
            cx,
            |api| api.sessions(query),
            |state, page, cx| {
                state.list = Load::Ready;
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
            |state, reason, cx| {
                if state.list != Load::Ready {
                    state.list = Load::Failed(reason);
                }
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
        let dir = self.directory.clone();
        self.call_then(
            "list agents",
            cx,
            |api| api.agents(&dir),
            |state, agents, cx| {
                state.store.agents = agents;
                cx.emit(Signal::Store(Change::Catalog));
            },
        );
        self.call_then(
            "list models",
            cx,
            |api| api.models(&dir),
            |state, models, cx| {
                state.store.models = models;
                cx.emit(Signal::Store(Change::Catalog));
            },
        );
        self.call_then(
            "list providers",
            cx,
            |api| api.providers(&dir),
            |state, providers, cx| {
                state.store.providers = providers;
                cx.emit(Signal::Store(Change::Catalog));
            },
        );
        self.call_then(
            "list commands",
            cx,
            |api| api.commands(&dir),
            |state, commands, cx| {
                state.store.commands = commands;
                cx.emit(Signal::Store(Change::Catalog));
            },
        );
        self.call_then(
            "read permissions",
            cx,
            |api| api.permissions(&dir),
            |state, permissions, cx| {
                state.store.permissions = permissions;
                cx.emit(Signal::Store(Change::Permissions));
            },
        );
        self.call_then(
            "read questions",
            cx,
            |api| api.forms(&dir),
            |state, forms, cx| {
                state.store.forms = forms;
                cx.emit(Signal::Store(Change::Forms));
            },
        );
        self.call_then(
            "read usage limits",
            cx,
            |api| api.limits(&dir),
            |state, limits, cx| {
                state.store.limits = limits;
                cx.emit(Signal::Store(Change::Catalog));
            },
        );
        // Events were missed while disconnected, so open transcripts are fetched again.
        for id in self.family() {
            self.loading.remove(&id);
            self.reload(id, cx);
        }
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
                state.connection = Connection::Failed(format!("{error:#}").into());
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
    while let Ok(item) = stream.recv().await {
        let alive = this.update(cx, |state, cx| match item {
            StreamItem::Connected => {
                state.connection = Connection::Live;
                cx.emit(Signal::Connection);
                state.refresh(cx);
                cx.notify();
            }
            StreamItem::Event(event) => state.apply(&event, cx),
            StreamItem::Disconnected { reason } => {
                state.connection = Connection::Lost(reason.into());
                cx.emit(Signal::Connection);
                cx.notify();
            }
        });
        if alive.is_err() {
            return;
        }
    }
}
