//! Everything the views share: the live store, the open session, the playhead.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use banyan_client::api::{CreateSession, Delivery, Prompt, SessionQuery};
use banyan_client::goal::{self, GoalState};
use banyan_client::plan::PlanState;
use banyan_client::queue::{self, Waiter};
use banyan_client::spend::{LimitSource, Spend};
use banyan_client::stress::Size;
use banyan_client::{
    Api, Change, Event, Id, Millis, StreamItem, demo, discovery, events, model::*, session_tools, store::Store, stress,
};
use futures::channel::oneshot;
use gpui_kit::{AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};

use crate::views::sessions::tool_client;

/// Messages fetched per page. Older ones load when the user scrolls up.
const PAGE: u32 = 80;
const SESSIONS: u32 = 200;
/// Subagents whose steps load with their lead, newest first.
const SUBAGENTS: usize = 24;
const SEARCH_EVERY: Duration = Duration::from_secs(3);
/// A folder with many logins, plugins and skills can take most of a minute to open on a busy computer.
const FOLDER_PATIENCE: Duration = Duration::from_secs(120);
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// One login changes several lists at once, so their news is collected before asking again.
const NEWS_SETTLES: Duration = Duration::from_millis(400);
/// Words arrive one by one from every agent at once. Showing them 30 times a second looks the same
/// as showing each on its own, and draws the window far less often.
const WORDS_STEP: Duration = Duration::from_millis(33);

/// Resolves when the server took a message, or with why it did not.
// Wrapped so a view that does not care is not warned about an unused future.
pub struct Receipt(pub oneshot::Receiver<Result<(), String>>);

/// One message waiting for its session, and where its outcome goes.
type Pending = (Prompt, oneshot::Sender<Result<(), String>>);

pub enum Source {
    /// A scripted session, or made-up ones of this size.
    Demo(Option<Size>),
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
    Plan,
    Map,
    Fleet,
    Review,
    Terminal,
    Insight,
    Follow,
}

impl Stage {
    pub const ALL: [(Self, &'static str); 8] = [
        (Self::Grove, "Grove"),
        (Self::Plan, "Plan"),
        (Self::Map, "Code map"),
        (Self::Fleet, "Agents"),
        (Self::Review, "Review"),
        (Self::Terminal, "Terminal"),
        (Self::Insight, "Insight"),
        (Self::Follow, "Follow"),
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
    /// The pointer rests on one agent somewhere, or left it.
    Pointed,
    /// The pointer rests on one file somewhere, or left it.
    PointedFile,
    Stage,
    Connection,
    /// The time machine moved, or went back to live.
    Playhead,
    /// The chat input should take over this text.
    Ask(SharedString),
    /// Something the user asked for is done.
    Done(SharedString),
    /// Something failed that the user should read.
    Notice(SharedString),
    /// A session's goal changed or finished loading.
    Goal(Id),
    /// A session's plan or to-do list changed or finished loading.
    Plan(Id),
    /// What the open session may cost changed, or agents began or stopped waiting because of it.
    Spend(Id),
    /// Claude Code needs a new login, which its own command does in the terminal.
    ClaudeSignIn,
}

/// A file as a view shows it. `folder` is where the agent that named it works.
#[derive(Clone, Debug, PartialEq)]
pub struct PointedFile {
    pub folder: String,
    pub path: String,
    /// The first and last line it is about, counted from 1.
    pub lines: Option<(u32, u32)>,
}

pub struct AppState {
    pub store: Store,
    pub api: Option<Api>,
    pub connection: Connection,
    /// The session whose tree and chat are open. Always a root.
    pub active: Option<Id>,
    /// The agent picked out inside the open tree, whose chat shows.
    pub focus: Option<Id>,
    /// The agent under the pointer, in whichever view that is. Every view that shows it lights it up.
    pub pointed: Option<Id>,
    /// The file under the pointer, in whichever view that is.
    pub pointed_file: Option<PointedFile>,
    pub stage: Stage,
    /// The moment being looked at, or None while following live.
    pub playhead: Option<Millis>,
    /// The project folder new sessions and tools run in.
    pub directory: String,
    /// Opened without a folder: the session list has to say where to go first.
    find_folder: bool,
    /// Counts folder loads, so an answer for an earlier one is dropped.
    folder_load: u64,
    /// Lists the service said have changed, waiting to be fetched again together.
    stale: HashSet<Part>,
    _stale: Option<Task<()>>,
    /// A listing of sessions is on its way, so the list shows it is loading.
    pub listing_sessions: bool,
    pub demo: Option<Arc<demo::Seed>>,
    /// Picked in the composer for the next new session. None leaves the server's default.
    pub new_agent: Option<String>,
    pub new_model: Option<ModelRef>,
    default_model: Option<ModelRef>,
    /// Favourites from the terminal app, offered first.
    pub favourites: Vec<ModelRef>,
    /// The service is still opening this folder, so an empty list means little.
    pub opening: bool,
    /// Questions that were waiting when their folder was first read, so not news.
    pub found: HashSet<String>,
    read: HashSet<(&'static str, String)>,
    /// Transcripts on their way: which request, and whether something happened to them meanwhile.
    loading: HashMap<Id, (u64, bool)>,
    loads: u64,
    /// Messages sent before the server has made their session, each with where its answer goes.
    starting: Option<Rc<RefCell<Vec<Pending>>>>,
    /// Looks for a service that came back at another address.
    _search: Option<Task<()>>,
    /// The connection to the service; dropping it disconnects.
    _link: Option<Task<()>>,
    /// Each session's goal from the goal plugin, absent when there is none.
    goals: HashMap<Id, GoalState>,
    /// Counts goal loads and changes, so a slow fetch never overwrites a newer change.
    goal_turns: HashMap<Id, u64>,
    goal_clock: u64,
    /// Each session's plan and to-do list from the plan plugin, absent when it has neither.
    plans: HashMap<Id, Arc<PlanState>>,
    /// Counts plan changes, so a slow fetch never overwrites a newer change.
    plan_turns: HashMap<Id, u64>,
    spends: HashMap<Id, Spend>,
    /// Counts what was heard about spending, so an older answer cannot replace a newer one.
    spend_turn: u64,
    /// Agents of a root session that wait for a free slot.
    queues: HashMap<Id, Vec<Waiter>>,
    queue_check: Option<Task<()>>,
    /// Streamed words that wait for the next step, oldest first.
    words: Vec<Event>,
    /// Runs while words stream in.
    words_step: Option<Task<()>>,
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
            pointed: None,
            pointed_file: None,
            stage: Stage::Grove,
            playhead: None,
            directory: String::new(),
            find_folder: false,
            folder_load: 0,
            stale: HashSet::new(),
            _stale: None,
            listing_sessions: false,
            demo: None,
            new_agent: None,
            new_model: None,
            default_model: None,
            favourites: Vec::new(),
            opening: false,
            found: HashSet::new(),
            read: HashSet::new(),
            loading: HashMap::new(),
            loads: 0,
            starting: None,
            _search: None,
            _link: None,
            goals: HashMap::new(),
            goal_turns: HashMap::new(),
            goal_clock: 0,
            plans: HashMap::new(),
            plan_turns: HashMap::new(),
            spends: HashMap::new(),
            spend_turn: 0,
            queues: HashMap::new(),
            queue_check: None,
            words: Vec::new(),
            words_step: None,
        };
        match source {
            Source::Demo(size) => {
                state.directory = std::env::current_dir().map(|dir| dir.display().to_string()).unwrap_or_default();
                state.start_demo(size, cx);
            }
            Source::Service { directory } => {
                let start = directory.or_else(started_in);
                state.find_folder = start.is_none();
                state.directory = start.or_else(home).unwrap_or_default();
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
    /// Timeline and fleet views draw this; chat reads the playhead itself.
    pub fn moment(&self) -> Millis {
        self.playhead.unwrap_or_else(now)
    }

    pub fn is_live(&self) -> bool {
        self.playhead.is_none()
    }

    /// The agent the shown session has, or a new one would get. The service lists its default first.
    pub fn agent_in_use(&self) -> Option<String> {
        let chosen = match self.shown() {
            Some(id) => self.store.session(id).and_then(|session| session.info.agent.clone()),
            None => self.new_agent.clone(),
        };
        let first = || self.store.agents.iter().find(|agent| !agent.hidden && agent.mode != "subagent");
        chosen.or_else(|| first().map(|agent| agent.id.clone()))
    }

    /// The model the shown session has, or a new one would get, by the service's own order.
    pub fn model_in_use(&self) -> Option<ModelRef> {
        let chosen = match self.shown() {
            Some(id) => self.store.session(id).and_then(|session| session.info.model.clone()),
            None => self.new_model.clone(),
        };
        chosen
            .or_else(|| {
                let agent = self.agent_in_use()?;
                let named = self.store.agents.iter().find(|known| known.id == agent)?.model.clone()?;
                self.store.model(&named).is_some_and(|model| model.enabled).then_some(named)
            })
            .or_else(|| self.default_model.clone())
    }

    /// The session whose transcript the chat shows.
    pub fn shown(&self) -> Option<&Id> {
        self.focus.as_ref().or(self.active.as_ref())
    }

    pub fn goal(&self, id: &Id) -> Option<&GoalState> {
        self.goals.get(id)
    }

    /// Asks the goal plugin for a session's goal. A service without the plugin shows no goal.
    pub fn load_goal(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let directory = self.directory_of(&id);
        self.goal_clock += 1;
        let turn = self.goal_clock;
        self.goal_turns.insert(id.clone(), turn);
        cx.spawn(async move |this, cx| {
            let answer = api
                .rpc::<serde_json::Value>(
                    directory,
                    "opencode.goal",
                    "get",
                    serde_json::json!({ "sessionID": id.as_ref() }),
                )
                .await;
            this.update(cx, |state, cx| {
                if state.goal_turns.get(&id) != Some(&turn) {
                    return;
                }
                let goal = answer.ok().and_then(|value| goal::parse_goal(&value));
                match goal {
                    Some(goal) => {
                        state.goals.insert(id.clone(), goal);
                    }
                    None => {
                        state.goals.remove(&id);
                    }
                }
                cx.emit(Signal::Goal(id));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn hear_goal(&mut self, data: &serde_json::Value, cx: &mut Context<Self>) {
        let Some(id) = data.get("sessionID").and_then(serde_json::Value::as_str).map(Id::from) else { return };
        self.goal_clock += 1;
        let turn = self.goal_clock;
        self.goal_turns.insert(id.clone(), turn);
        let goal = data.get("goal").and_then(goal::parse_goal);
        match goal {
            Some(goal) => {
                self.goals.insert(id.clone(), goal);
            }
            None => {
                self.goals.remove(&id);
            }
        }
        cx.emit(Signal::Goal(id));
    }

    /// The spending limit of a root session. None while unknown, and with a service that has no limits.
    pub fn spend(&self, root: &Id) -> Option<&Spend> {
        self.spends.get(root)
    }

    /// Agents the open session asked for that wait for a free slot, oldest first.
    pub fn queue(&self) -> &[Waiter] {
        self.active.as_ref().and_then(|root| self.queues.get(root)).map_or(&[][..], Vec::as_slice)
    }

    /// Asks which agents wait. Changes come in bursts, so one question answers all of a second's.
    fn check_queue(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let (Some(api), Some(root)) = (self.api.clone(), self.active.clone()) else { return };
        if self.queue_check.is_some() {
            return;
        }
        let directory = self.directory_of(&root);
        self.queue_check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            // What changes from here on needs a new question.
            this.update(cx, |state, _| state.queue_check.take().map(Task::detach)).ok();
            let input = serde_json::json!({ "sessionID": root.as_ref() });
            let answer = api.rpc::<serde_json::Value>(directory, "banyancode.mesh", "queue", input).await;
            this.update(cx, |state, cx| {
                let waiting = answer.map(|value| queue::parse(&value)).unwrap_or_default();
                if state.queues.get(&root).map_or(&[][..], Vec::as_slice) != waiting.as_slice() {
                    state.queues.insert(root, waiting);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Asks the spending plugin about a root session. A service without the plugin shows no limit.
    pub fn load_spend(&mut self, root: Id, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let directory = self.directory_of(&root);
        let turn = self.spend_turn;
        cx.spawn(async move |this, cx| {
            let input = serde_json::json!({ "sessionID": root.as_ref() });
            let answer = api.rpc::<serde_json::Value>(directory, "banyancode.spend", "get", input).await;
            this.update(cx, |state, cx| {
                // A change heard since then is newer than this answer.
                if state.spend_turn == turn
                    && let Ok(value) = answer
                {
                    state.put_spend(&value, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn put_spend(&mut self, value: &serde_json::Value, cx: &mut Context<Self>) {
        let Some(spend) = Spend::parse(value) else { return };
        self.spend_turn += 1;
        let root = spend.root.clone();
        self.spends.insert(root.clone(), spend);
        cx.emit(Signal::Spend(root));
        cx.notify();
    }

    /// Sets what the open session may cost, or lets it cost anything with None. It shows at once and is taken
    /// back when the service refuses.
    pub fn limit_spending(&mut self, limit: Option<f64>, cx: &mut Context<Self>) {
        let input = |root: &Id| serde_json::json!({ "sessionID": root.as_ref(), "limit": limit });
        self.change_spending(limit, LimitSource::Session, input, cx);
    }

    /// Drops the open session's own limit, so the one from the settings file counts again.
    pub fn default_spending(&mut self, cx: &mut Context<Self>) {
        let input = |root: &Id| serde_json::json!({ "sessionID": root.as_ref(), "useDefault": true });
        self.change_spending(None, LimitSource::None, input, cx);
    }

    fn change_spending(
        &mut self,
        limit: Option<f64>,
        source: LimitSource,
        input: impl FnOnce(&Id) -> serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.active.clone() else { return };
        let Some(before) = self.spends.get(&root).cloned() else { return };
        let released = limit.is_none_or(|limit| limit > before.spent);
        let next = Spend {
            limit,
            source,
            waiting: if released { Vec::new() } else { before.waiting.clone() },
            ..before.clone()
        };
        self.spends.insert(root.clone(), next);
        self.spend_turn += 1;
        cx.emit(Signal::Spend(root.clone()));
        cx.notify();
        if self.demo.is_some() {
            return;
        }
        let (directory, input) = (self.directory_of(&root), input(&root));
        self.attempt(
            "change the spending limit",
            cx,
            |api| api.rpc::<serde_json::Value>(directory, "banyancode.spend", "set", input),
            move |state, answer, cx| {
                let Ok(value) = answer else {
                    state.spends.insert(root.clone(), before);
                    cx.emit(Signal::Spend(root));
                    return cx.notify();
                };
                if let Some(error) = value.get("error").and_then(serde_json::Value::as_str) {
                    state.notice(error.to_owned(), cx);
                }
                state.put_spend(value.get("state").unwrap_or(&serde_json::Value::Null), cx);
            },
        );
    }

    pub fn plan(&self, id: &Id) -> Option<Arc<PlanState>> {
        self.plans.get(id).cloned()
    }

    /// Asks the plan plugin for a session's plan. A service without the plugin shows none.
    pub fn load_plan(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let directory = self.directory_of(&id);
        let turn = self.plan_turns.get(&id).copied().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let input = serde_json::json!({ "sessionID": id.as_ref() });
            let answer = api.rpc::<serde_json::Value>(directory, "banyancode.plan", "get", input).await;
            this.update(cx, |state, cx| {
                // A change heard since then is newer than this answer.
                if state.plan_turns.get(&id).copied().unwrap_or_default() == turn {
                    state.put_plan(id, answer.as_ref().unwrap_or(&serde_json::Value::Null), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether the service has answered about this session's plan, even with none.
    pub fn plan_known(&self, id: &Id) -> bool {
        self.api.is_none() || self.plan_turns.contains_key(id)
    }

    fn put_plan(&mut self, id: Id, value: &serde_json::Value, cx: &mut Context<Self>) {
        *self.plan_turns.entry(id.clone()).or_default() += 1;
        let state = PlanState::parse(value);
        if state == PlanState::default() {
            self.plans.remove(&id);
        } else {
            self.plans.insert(id.clone(), Arc::new(state));
        }
        cx.emit(Signal::Plan(id));
        cx.notify();
    }

    /// Records that the user agrees with the plan as it is now, and tells an agent that waits for it to go on.
    /// An agent already at work keeps going and only the mark changes.
    pub fn approve_plan(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.active.clone() else { return };
        let Some(version) = self.plans.get(&root).and_then(|state| state.plan.as_ref()).map(|plan| plan.version) else {
            return;
        };
        let waiting = self.store.session(&root).is_some_and(|session| !session.run.is_live());
        if self.demo.is_some() {
            if let Some(plan) = self.plans.get_mut(&root).and_then(|state| Arc::make_mut(state).plan.as_mut()) {
                plan.approved = Some(version);
            }
            cx.emit(Signal::Plan(root));
            return cx.notify();
        }
        let directory = self.directory_of(&root);
        let input = serde_json::json!({ "sessionID": root.as_ref(), "version": version });
        self.attempt(
            "approve the plan",
            cx,
            |api| api.rpc::<serde_json::Value>(directory, "banyancode.plan", "approve", input),
            move |state, answer, cx| {
                let Ok(value) = answer else { return };
                state.put_plan(root.clone(), &value, cx);
                if waiting {
                    state.carry_out(root, cx);
                }
            },
        );
    }

    /// Sends the go-ahead. The plan agent may not edit files, so another one has to carry the plan out.
    fn carry_out(&mut self, id: Id, cx: &mut Context<Self>) {
        let prompt = Prompt { text: "I approve the plan. Carry it out.".to_owned(), ..Default::default() };
        let send = move |state: &mut Self, id: Id, cx: &mut Context<Self>| {
            let (done, _) = oneshot::channel();
            state.deliver(id, VecDeque::from([(prompt, done)]), cx);
        };
        let planning = self.store.session(&id).is_some_and(|session| session.info.agent.as_deref() == Some("plan"));
        if !planning {
            return send(self, id, cx);
        }
        let agent = id.clone();
        self.attempt(
            "switch to the build agent",
            cx,
            move |api| api.switch_agent(&agent, "build"),
            move |state, answer, cx| {
                if answer.is_ok() {
                    send(state, id, cx);
                }
            },
        );
    }

    /// The folder a session works in, which is where the service runs its plugins.
    pub fn directory_of(&self, id: &Id) -> Option<String> {
        self.store
            .session(id)
            .map(|session| session.info.location.directory.clone())
            .filter(|directory| !directory.is_empty())
            .or_else(|| (!self.directory.is_empty()).then(|| self.directory.clone()))
    }

    /// The open session and all its subagents, parents before children.
    pub fn family(&self) -> Vec<Id> {
        self.active.as_ref().map_or_else(Vec::new, |id| self.store.family(id))
    }

    /// Agents of the open session that finished before its newest turn began.
    pub fn earlier(&self) -> HashSet<Id> {
        finished_earlier(&self.store, &self.family(), self.moment())
    }

    pub fn open(&mut self, id: Id, cx: &mut Context<Self>) {
        let root = self.store.root_of(&id).map_or_else(|| id.clone(), |root| root.info.id.clone());
        self.focus = (root != id).then_some(id);
        self.starting = None;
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
        if let Some(shown) = self.shown().cloned() {
            self.load_goal(shown, cx);
        }
        if let Some(root) = self.active.clone() {
            self.load_plan(root.clone(), cx);
            self.load_spend(root, cx);
            self.queue_check = None;
            self.check_queue(Duration::ZERO, cx);
        }
        cx.emit(Signal::Active);
        cx.notify();
    }

    pub fn enter(&mut self, directory: String, cx: &mut Context<Self>) {
        if self.directory == directory {
            return;
        }
        self.directory = directory;
        self.find_folder = false;
        if self.api.is_some() {
            self.load_folder(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.active = None;
        self.focus = None;
        self.starting = None;
        self.playhead = None;
        self.pointed = None;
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
        if let Some(shown) = self.shown().cloned() {
            self.load_goal(shown, cx);
        }
        cx.emit(Signal::Focus);
        cx.notify();
    }

    /// Only a signal, not a notify: the pointer moves often and most views show nothing of it.
    pub fn point_at(&mut self, id: Option<Id>, cx: &mut Context<Self>) {
        if self.pointed != id {
            self.pointed = id;
            cx.emit(Signal::Pointed);
        }
    }

    /// The pointer left this agent. It may already be on the next one, which then stays.
    pub fn point_away(&mut self, id: &Id, cx: &mut Context<Self>) {
        if self.pointed.as_ref() == Some(id) {
            self.point_at(None, cx);
        }
    }

    pub fn point_at_file(&mut self, file: Option<PointedFile>, cx: &mut Context<Self>) {
        if self.pointed_file != file {
            self.pointed_file = file;
            cx.emit(Signal::PointedFile);
        }
    }

    /// Mentions a file in the chat input, ready for a question about it.
    pub fn ask(&mut self, path: &str, cx: &mut Context<Self>) {
        self.ask_text(&format!("@{path} "), cx);
    }

    /// Puts the start of a question in the chat input.
    pub fn ask_text(&mut self, text: &str, cx: &mut Context<Self>) {
        cx.emit(Signal::Ask(text.to_owned().into()));
    }

    /// Goes back to before the last user message and puts its text back in the message box.
    pub fn undo_last_message(&mut self, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            self.notice("Undoing a message is not available in the demo.", cx);
            return;
        }
        let Some(id) = self.shown().cloned() else {
            self.notice("Open a session first.", cx);
            return;
        };
        let revert = self
            .store
            .session(&id)
            .and_then(|session| session.info.revert.as_ref().map(|revert| revert.message.clone()));
        let target = self
            .store
            .transcript(&id)
            .and_then(|transcript| session_tools::undo_target(&transcript.messages, revert.as_deref()));
        let Some((message, text)) = target else {
            self.notice("There is no earlier message to undo.", cx);
            return;
        };
        let Some(api) = self.api.clone() else {
            self.notice("Could not undo the last message: the service is not connected.", cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = async {
                api.interrupt(&id).await?;
                api.wait_session(&id).await?;
                api.stage_revert(&id, &message, true).await?;
                Ok::<(), banyan_client::ApiError>(())
            }
            .await;
            this.update(cx, |state, cx| match result {
                // The banner over the message box says what happened.
                Ok(()) => cx.emit(Signal::Ask(text.clone().into())),
                Err(error) => state.notice(format!("Could not undo the last message: {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Steps forward from the last undo, or clears the revert mark at the end.
    pub fn redo_message(&mut self, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            self.notice("Redoing a message is not available in the demo.", cx);
            return;
        }
        let Some(id) = self.shown().cloned() else {
            self.notice("Open a session first.", cx);
            return;
        };
        let revert = self
            .store
            .session(&id)
            .and_then(|session| session.info.revert.as_ref().map(|revert| revert.message.clone()));
        let messages = self.store.transcript(&id).map(|transcript| transcript.messages.as_slice()).unwrap_or_default();
        let Some(action) = session_tools::redo_target(messages, revert.as_deref()) else {
            self.notice("There is nothing to redo.", cx);
            return;
        };
        match action {
            session_tools::Redo::Clear => self.call_then(
                "redo the last message",
                cx,
                |api| api.clear_revert(&id),
                |state, (), cx| state.done("Went forward to the latest message.", cx),
            ),
            session_tools::Redo::Stage { message } => self.call_then(
                "redo the last message",
                cx,
                |api| api.stage_revert(&id, &message, true),
                |state, _, cx| state.done("Went forward one message.", cx),
            ),
        }
    }

    /// Asks the service to compact the open conversation.
    pub fn compact_session(&mut self, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            self.notice("Compacting the conversation is not available in the demo.", cx);
            return;
        }
        let Some(id) = self.shown().cloned() else {
            self.notice("Open a session first.", cx);
            return;
        };
        self.call_then(
            "compact the conversation",
            cx,
            |api| api.compact(&id),
            |state, (), cx| state.done("Asked the service to compact this conversation.", cx),
        );
    }

    /// Forks the open session and opens the copy.
    pub fn fork_shown(&mut self, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            self.notice("Forking a session is not available in the demo.", cx);
            return;
        }
        let Some(id) = self.shown().cloned() else {
            self.notice("Open a session first.", cx);
            return;
        };
        self.call_then(
            "fork the session",
            cx,
            |api| api.fork_session(&id, None),
            |state, info, cx| {
                let id = info.id.clone();
                state.store.put_session(info);
                cx.emit(Signal::Store(Change::Sessions));
                state.open(id, cx);
                state.done("Forked the session.", cx);
            },
        );
    }

    /// Re-reads configuration, then refreshes the lists the app shows.
    pub fn reload_configuration(&mut self, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            self.notice("Reloading configuration is not available in the demo.", cx);
            return;
        }
        self.call_then(
            "reload configuration",
            cx,
            |api| api.reload_configuration(),
            |state, (), cx| {
                state.refresh(cx);
                state.done("Reloaded configuration and refreshed the lists.", cx);
            },
        );
    }

    /// Stops and starts the managed service, then connects again.
    pub fn restart_service(&mut self, cx: &mut Context<Self>) {
        if self.demo.is_some() {
            self.notice("Restarting the service is not available in the demo.", cx);
            return;
        }
        if discovery::uses_named_server() {
            self.notice("The app is connected to a server address you set, so it cannot restart it.", cx);
            return;
        }
        if self.api.is_none() {
            self.notice("Could not restart the service: it is not connected.", cx);
            return;
        }
        let (progress, steps) = async_channel::unbounded::<String>();
        self._link = Some(cx.spawn(async move |this, cx| {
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
            let result = discovery::restart(move |step| {
                let _ = progress.try_send(step.to_owned());
            })
            .await;
            match result {
                Ok(_) => {
                    this.update(cx, |state, cx| {
                        state.done("Restarted the service. Connecting again.", cx);
                        state.connect(cx);
                    })
                    .ok();
                }
                Err(error) => {
                    this.update(cx, |state, cx| {
                        state.connection = Connection::Lost(error.to_string().into());
                        cx.emit(Signal::Connection);
                        state.notice(format!("Could not restart the service: {error}"), cx);
                        cx.notify();
                    })
                    .ok();
                }
            }
        }));
        self.connection = Connection::Starting("Restarting the BanyanCode service".into());
        cx.emit(Signal::Connection);
        cx.notify();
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

    /// Opens `session` at `at`: the one open, focus and seek path Insight and search share.
    /// `root` names the lead when the store cannot yet tell which lead `session` belongs to.
    pub fn open_at(&mut self, root: Option<&Id>, session: &Id, at: Option<Millis>, cx: &mut Context<Self>) {
        if self.shown() != Some(session) {
            self.open(root.unwrap_or(session).clone(), cx);
            self.focus_on(Some(session.clone()), cx);
        }
        self.seek(at, cx);
    }

    /// The terminal shows itself once its tab is open, or it would open an empty shell first.
    pub fn sign_in_to_claude(&mut self, cx: &mut Context<Self>) {
        cx.emit(Signal::ClaudeSignIn);
    }

    pub fn done(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        cx.emit(Signal::Done(text.into()));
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
        self.attempt(what, cx, request, |state, answer, cx| {
            if let Ok(value) = answer {
                then(state, value, cx);
            }
        });
    }

    /// Like [`Self::call_then`], and also hands back why it failed, after telling the user.
    fn attempt<T, F>(
        &mut self,
        what: &'static str,
        cx: &mut Context<Self>,
        request: impl FnOnce(&Api) -> F,
        then: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) where
        T: 'static,
        F: Future<Output = Result<T, banyan_client::ApiError>> + 'static,
    {
        let Some(api) = &self.api else {
            let reason = if self.demo.is_some() { "not available in the demo" } else { "the service is not connected" };
            let message = format!("Could not {what}: {reason}.");
            self.notice(message.clone(), cx);
            return then(self, Err(message), cx);
        };
        let request = request(api);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| {
                let answer = answer.map_err(|error| format!("Could not {what}: {error}"));
                if let Err(message) = &answer {
                    state.notice(message.clone(), cx);
                }
                then(state, answer, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Sends a message to the shown session, or starts a new one in the current folder.
    /// The receipt says whether it arrived, so the composer can give the text back.
    pub fn send(&mut self, prompt: Prompt, cx: &mut Context<Self>) -> Receipt {
        let (done, receipt) = oneshot::channel();
        self.seek(None, cx);
        if self.demo.is_some() {
            let sent = match self.shown().cloned() {
                Some(id) => {
                    self.play(demo::reply(&id, &prompt.text, now()), cx);
                    Ok(())
                }
                None => Err("The demo cannot start new sessions. Open the sample session to try sending.".to_owned()),
            };
            let _ = done.send(sent);
            return Receipt(receipt);
        }
        if let Some(id) = self.shown().cloned() {
            self.deliver(id, VecDeque::from([(prompt, done)]), cx);
            return Receipt(receipt);
        }
        if let Some(waiting) = &self.starting {
            waiting.borrow_mut().push((prompt, done));
            return Receipt(receipt);
        }
        let create = CreateSession {
            directory: Some(self.directory.clone()),
            agent: self.new_agent.clone(),
            model: self.new_model.clone(),
            ..Default::default()
        };
        let waiting = Rc::new(RefCell::new(vec![(prompt, done)]));
        self.starting = Some(waiting.clone());
        self.attempt(
            "start a session",
            cx,
            |api| api.create_session(create),
            move |state, answer, cx| {
                // The user may have gone to another session since.
                let here = state.starting.as_ref().is_some_and(|starting| Rc::ptr_eq(starting, &waiting));
                if here {
                    state.starting = None;
                }
                let prompts = waiting.take();
                let info = match answer {
                    Ok(info) => info,
                    Err(reason) => {
                        for (_, done) in prompts {
                            let _ = done.send(Err(reason.clone()));
                        }
                        return;
                    }
                };
                let id = info.id.clone();
                state.store.put_session(info);
                state.store.set_messages(&id, Vec::new(), None);
                cx.emit(Signal::Store(Change::Sessions));
                if here {
                    state.open(id.clone(), cx);
                }
                state.deliver(id, prompts.into(), cx);
            },
        );
        Receipt(receipt)
    }

    /// A known `/name` runs that command, everything else is a prompt. Each message waits for the one before.
    fn deliver(&mut self, id: Id, mut prompts: VecDeque<Pending>, cx: &mut Context<Self>) {
        let Some((prompt, done)) = prompts.pop_front() else { return };
        let command = prompt.text.strip_prefix('/').and_then(|text| {
            let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
            self.store.commands.iter().any(|command| command.name == name).then(|| (name.to_owned(), rest.to_owned()))
        });
        if let Some((name, text)) = command {
            let request = {
                let id = id.clone();
                move |api: &Api| api.run_command(&id, &name, Prompt { text, ..prompt })
            };
            self.attempt("run the command", cx, request, move |_, answer, _| {
                let _ = done.send(answer.map(|_| ()));
            });
            // A command answers only once its work is done, so the next message goes now.
            return self.deliver(id, prompts, cx);
        }
        let request = {
            let id = id.clone();
            move |api: &Api| api.prompt(&id, prompt)
        };
        self.attempt("send the message", cx, request, move |state, answer, cx| {
            let _ = done.send(answer.map(|_| ()));
            state.deliver(id, prompts, cx);
        });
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

    /// Loads a transcript the watch features need to read, without opening it.
    pub fn load_session(&mut self, id: &Id, cx: &mut Context<Self>) {
        self.load(id.clone(), cx);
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
        if self.loading.contains_key(&id) {
            return;
        }
        self.loads += 1;
        let (load, whole) = (self.loads, cursor.is_none());
        self.loading.insert(id.clone(), (load, false));
        let request = api.messages(&id, PAGE, cursor);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| {
                // A reconnect asks again, and the first answer no longer counts.
                let Some(&(_, changed)) = state.loading.get(&id).filter(|(latest, _)| *latest == load) else { return };
                state.loading.remove(&id);
                match answer {
                    Ok(page) => {
                        // The page may hold these words already, so they go in before it.
                        state.tell_words(cx);
                        let change = put(&mut state.store, &id, page.items, page.older);
                        cx.emit(Signal::Store(change));
                        cx.notify();
                        if changed && whole {
                            state.reload(id, cx);
                        }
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
        if self.api.is_some() {
            self.load_agents(root.clone(), VecDeque::from([(root, None)]), cx);
        }
    }

    /// Lists the subagents of each session in turn, and those of the subagents after them.
    fn load_agents(&mut self, root: Id, mut parents: VecDeque<(Id, Option<String>)>, cx: &mut Context<Self>) {
        if self.active.as_ref() != Some(&root) {
            return;
        }
        let Some((parent, cursor)) = parents.pop_front() else { return };
        let query =
            SessionQuery { parent: Some(Some(parent.to_string())), limit: SESSIONS, cursor, ..Default::default() };
        self.call_then(
            "load its agents",
            cx,
            |api| api.sessions(query),
            move |state, page, cx| {
                let mut children: Vec<_> = page.items.iter().map(|info| (info.time.created, info.id.clone())).collect();
                children.sort_by(|a, b| b.0.total_cmp(&a.0));
                parents.extend(page.older.map(|cursor| (parent, Some(cursor))));
                parents.extend(children.iter().map(|(_, child)| (child.clone(), None)));
                if !children.is_empty() {
                    let change = state.store.set_sessions(page.items);
                    for (_, child) in children.into_iter().take(SUBAGENTS) {
                        state.load(child, cx);
                    }
                    cx.emit(Signal::Store(change));
                    cx.notify();
                }
                state.load_agents(root, parents, cx);
            },
        );
    }

    /// Takes in one event. Streamed words are gathered for a moment; anything else counts at once,
    /// after the words that came before it.
    pub fn hear(&mut self, event: Event, cx: &mut Context<Self>) {
        if !event.kind.ends_with(".delta") {
            self.tell_words(cx);
            return self.apply(&event, cx);
        }
        self.words.push(event);
        if self.words_step.is_some() {
            return;
        }
        self.tell_words(cx);
        self.words_step = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WORDS_STEP).await;
                let more = this.update(cx, |state, cx| {
                    let more = !state.words.is_empty();
                    state.tell_words(cx);
                    if !more {
                        state.words_step = None;
                    }
                    more
                });
                if !more.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    /// Puts the gathered words in the transcripts. Views hear of each message once.
    fn tell_words(&mut self, cx: &mut Context<Self>) {
        if self.words.is_empty() {
            return;
        }
        let mut told: Vec<Change> = Vec::new();
        for event in std::mem::take(&mut self.words) {
            for change in self.store.apply(&event) {
                if !told.contains(&change) {
                    told.push(change);
                }
            }
        }
        for change in told {
            cx.emit(Signal::Store(change));
        }
        cx.notify();
    }

    fn apply(&mut self, event: &Event, cx: &mut Context<Self>) {
        let changes = self.store.apply(event);
        self.hear_catalog(event, cx);
        if let Some(load) = event.str("sessionID").and_then(|id| self.loading.get_mut(id)) {
            load.1 = true;
        }
        if event.kind == "session.deleted" {
            self.forget(event.str("sessionID").unwrap_or_default(), cx);
        }
        for change in changes {
            if let Change::Rpc { name, data } = &change
                && name == "opencode.goal.changed"
            {
                self.hear_goal(data, cx);
            }
            if let Change::Rpc { name, data } = &change
                && name == "banyancode.plan.changed"
                && let Some(id) = data.get("sessionID").and_then(serde_json::Value::as_str)
            {
                self.put_plan(id.into(), data.get("state").unwrap_or(&serde_json::Value::Null), cx);
            }
            if let Change::Rpc { name, data } = &change
                && name == "banyancode.spend.updated"
            {
                self.put_spend(data.get("state").unwrap_or(&serde_json::Value::Null), cx);
            }
            // Agents only wait while others work, so a lead alone never asks.
            if let Change::Rpc { name, data } = &change
                && name == "banyancode.mesh.status.updated"
                && data.get("rootSessionID").and_then(serde_json::Value::as_str) == self.active.as_deref()
                && (self.family().len() > 1 || !self.queue().is_empty())
            {
                self.check_queue(Duration::from_secs(1), cx);
            }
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

    /// A login, plugin or agent changed in this folder, here or in another program.
    fn hear_catalog(&mut self, event: &Event, cx: &mut Context<Self>) {
        let Some(part) = Part::told_by(&event.kind) else { return };
        let here = event.location.as_ref().is_some_and(|location| location.directory == self.directory);
        if !here || self.api.is_none() {
            return;
        }
        self.stale.insert(part);
        if self._stale.is_some() {
            return;
        }
        self._stale = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NEWS_SETTLES).await;
            this.update(cx, |state, cx| {
                state._stale = None;
                for part in std::mem::take(&mut state.stale) {
                    state.load_part(part, cx);
                }
            })
            .ok();
        }));
    }

    fn forget(&mut self, id: &str, cx: &mut Context<Self>) {
        self.goals.remove(id);
        self.goal_turns.remove(id);
        self.plans.remove(id);
        self.plan_turns.remove(id);
        self.spends.remove(id);
        self.queues.remove(id);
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
                if this.update(cx, |state, cx| state.hear(beat.event, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn start_demo(&mut self, size: Option<Size>, cx: &mut Context<Self>) {
        let at = now();
        let (seed, script) = match size {
            Some(size) => (stress::seed(size, at), stress::script(size, at)),
            None => (demo::seed(at), demo::script(at)),
        };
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
        let running: Vec<String> = seed
            .sessions
            .iter()
            .filter(|session| session.time.busy.is_some() && session.time.idle.is_none())
            .map(|session| session.id.to_string())
            .collect();
        self.store.set_active(&running);
        self.connection = Connection::Demo;
        let active = seed.active.clone();
        self.plans.insert(active.clone(), Arc::new(PlanState::parse(&seed.plan)));
        self.put_spend(&seed.spend, cx);
        self.queues.insert(active.clone(), queue::parse(&seed.queue));
        self.demo = Some(Arc::new(seed));
        self.open(active, cx);
        self.play(script, cx);
    }

    /// Fetches everything that is not tied to one open session.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let known = self.store.roots().iter().map(|known| (known.info.id.clone(), known.info.time.updated)).collect();
        self.list_sessions(None, known, cx);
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
        if let Some(shown) = self.shown().cloned() {
            self.load_goal(shown, cx);
        }
        if let Some(root) = self.active.clone() {
            self.load_plan(root.clone(), cx);
            self.load_spend(root, cx);
            self.check_queue(Duration::ZERO, cx);
        }
    }

    /// Lists every session page by page. `known` holds those from before that no page has named yet.
    fn list_sessions(&mut self, cursor: Option<String>, mut known: HashMap<Id, Millis>, cx: &mut Context<Self>) {
        let first = cursor.is_none();
        if first {
            self.listing_sessions = true;
        }
        let query = SessionQuery { parent: Some(None), limit: SESSIONS, cursor, ..Default::default() };
        self.attempt(
            "list sessions",
            cx,
            |api| api.sessions(query),
            move |state, answer, cx| {
                let Ok(page) = answer else {
                    state.listing_sessions = false;
                    state.settle_folder(cx);
                    cx.notify();
                    return;
                };
                for info in &page.items {
                    known.remove(&info.id);
                }
                let change = state.store.set_sessions(page.items);
                cx.emit(Signal::Store(change));
                cx.notify();
                state.settle_folder(cx);
                if first || page.older.is_none() {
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
                }
                match page.older {
                    Some(cursor) => state.list_sessions(Some(cursor), known, cx),
                    None => {
                        state.listing_sessions = false;
                        state.drop_missing(known, cx);
                    }
                }
            },
        );
    }

    /// Forgets sessions that were deleted or archived elsewhere while disconnected.
    fn drop_missing(&mut self, known: HashMap<Id, Millis>, cx: &mut Context<Self>) {
        let before = self.store.sessions.len();
        for (id, updated) in known {
            // One used since the listing began may have moved past the page being read.
            if self.store.session(&id).is_none_or(|session| session.info.time.updated != updated) {
                continue;
            }
            if self.active.as_ref() == Some(&id) {
                self.check_open(id, cx);
                continue;
            }
            self.store.sessions.shift_remove(&id);
            self.store.transcripts.remove(&id);
            self.store.inbox.remove(&id);
        }
        if self.store.sessions.len() != before {
            cx.emit(Signal::Store(Change::Sessions));
            cx.notify();
        }
    }

    /// The open session is not listed: it stays when it was archived, and closes when it is gone.
    fn check_open(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(api) = &self.api else { return };
        let request = api.session(&id);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(info) => {
                    state.store.put_session(info);
                    cx.emit(Signal::Store(Change::Sessions));
                    cx.notify();
                }
                Err(error) if error.status == Some(404) => {
                    state.store.sessions.shift_remove(&id);
                    state.forget(&id, cx);
                    cx.emit(Signal::Store(Change::Sessions));
                }
                Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    /// Opened without a folder, for example from the Start menu: go where the user last worked.
    fn settle_folder(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.find_folder) {
            return;
        }
        if let Some(last) = last_folder(&self.store) {
            self.directory = last;
        }
        self.load_folder(cx);
        cx.emit(Signal::Store(Change::Catalog));
        cx.notify();
    }

    fn load_folder(&mut self, cx: &mut Context<Self>) {
        // Opening a folder is slow for the service, so the right one is found first.
        if self.find_folder {
            return;
        }
        self.folder_load += 1;
        self.opening = true;
        cx.spawn(async move |this, cx| {
            let favourites = discovery::favourites().await;
            this.update(cx, |state, cx| {
                state.favourites = favourites;
                cx.emit(Signal::Store(Change::Catalog));
            })
            .ok();
        })
        .detach();
        for part in [Part::Agents, Part::Models, Part::Providers, Part::Commands] {
            self.load_part(part, cx);
        }
        self.fetch(
            "read permissions",
            Change::Permissions,
            cx,
            |api, dir| api.permissions(dir),
            |state, dir, it| {
                state.take_note(dir, "permission", it.iter().map(|ask| &ask.id));
                state.store.set_permissions(dir, it);
            },
        );
        self.fetch(
            "read questions",
            Change::Forms,
            cx,
            |api, dir| api.forms(dir),
            |state, dir, it| {
                state.take_note(dir, "form", it.iter().map(|form| &form.id));
                state.store.set_forms(dir, it);
            },
        );
        self.load_limits(cx);
    }

    pub fn load_limits(&mut self, cx: &mut Context<Self>) {
        self.fetch(
            "read usage limits",
            Change::Catalog,
            cx,
            |api, dir| api.limits(dir),
            |state, _, it| state.store.limits = it,
        );
    }

    /// Re-reads the agent list after a settings change.
    pub fn refresh_agents(&mut self, cx: &mut Context<Self>) {
        self.load_part(Part::Agents, cx);
    }

    /// Re-reads models and providers after asking the service for a fresh list.
    pub fn refresh_models(&mut self, cx: &mut Context<Self>) {
        self.load_part(Part::Models, cx);
        self.load_part(Part::Providers, cx);
    }

    fn load_part(&mut self, part: Part, cx: &mut Context<Self>) {
        let change = Change::Catalog;
        match part {
            Part::Agents => self.fetch(
                "list agents",
                change,
                cx,
                |api, dir| api.agents(dir),
                |state, _, it| state.store.agents = it,
            ),
            Part::Models => {
                self.fetch(
                    "find the default model",
                    change.clone(),
                    cx,
                    |api, dir| api.default_model(dir),
                    |state, _, it| {
                        state.default_model = it.map(|it| ModelRef { id: it.id, provider: it.provider, variant: None });
                    },
                );
                self.fetch(
                    "list models",
                    change,
                    cx,
                    |api, dir| api.models(dir),
                    |state, _, it| {
                        state.store.models = it;
                        state.opening = false;
                    },
                );
            }
            Part::Providers => self.fetch(
                "list providers",
                change,
                cx,
                |api, dir| api.providers(dir),
                |state, _, it| state.store.providers = it,
            ),
            Part::Commands => self.fetch(
                "list commands",
                change,
                cx,
                |api, dir| api.commands(dir),
                |state, _, it| state.store.commands = it,
            ),
        }
    }

    /// The first list of a folder only shows what was already waiting there.
    fn take_note<'a>(&mut self, dir: &str, kind: &'static str, ids: impl Iterator<Item = &'a String>) {
        if self.read.insert((kind, dir.to_owned())) {
            self.found.extend(ids.cloned());
        }
    }

    /// Asks for one list of the open folder, and waits while the service is still opening that folder.
    fn fetch<T, F>(
        &mut self,
        what: &'static str,
        change: Change,
        cx: &mut Context<Self>,
        request: impl Fn(&Api, &str) -> F + 'static,
        put: impl FnOnce(&mut Self, &str, T) + 'static,
    ) where
        T: 'static,
        F: Future<Output = Result<T, banyan_client::ApiError>> + 'static,
    {
        let Some(api) = self.api.clone() else { return };
        let (dir, load, asked) = (self.directory.clone(), self.folder_load, Instant::now());
        cx.spawn(async move |this, cx| {
            let answer = loop {
                let answer = request(&api, &dir).await;
                let early = matches!(&answer, Err(error) if error.may_pass());
                if !early || asked.elapsed() > FOLDER_PATIENCE {
                    break answer;
                }
                cx.background_executor().timer(ASK_AGAIN).await;
                // Another folder or a new connection asks for itself.
                if !this.read_with(cx, |state, _| state.folder_load == load).unwrap_or(false) {
                    return;
                }
            };
            this.update(cx, |state, cx| {
                if state.folder_load != load {
                    return;
                }
                match answer {
                    Ok(answer) => {
                        put(state, &dir, answer);
                        cx.emit(Signal::Store(change));
                        cx.notify();
                    }
                    Err(error) => {
                        state.opening = false;
                        state.notice(format!("Could not {what}: {error}"), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}

/// One of the lists a folder's plugins decide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Part {
    Agents,
    Models,
    Providers,
    Commands,
}

impl Part {
    fn told_by(kind: &str) -> Option<Self> {
        match kind {
            "agent.updated" => Some(Self::Agents),
            "model.updated" => Some(Self::Models),
            "provider.updated" => Some(Self::Providers),
            "command.updated" => Some(Self::Commands),
            _ => None,
        }
    }
}

/// The folder the app was started in, unless that only says where the app itself is.
fn started_in() -> Option<String> {
    let here = std::env::current_dir().ok()?;
    let program = std::env::current_exe().ok()?;
    let system = std::env::var_os("SystemRoot").map(PathBuf::from);
    chosen(&here, &program, system.as_deref()).then(|| here.display().to_string())
}

/// Shortcuts start an app in its own folder, and Windows starts some in its system folder.
fn chosen(here: &Path, program: &Path, system: Option<&Path>) -> bool {
    // Windows gives the same folder in different letter cases.
    let plain = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    let own = program.parent().is_some_and(|folder| plain(folder) == plain(here));
    let windows = system.is_some_and(|system| plain(here).starts_with(plain(system)));
    !own && !windows && here.parent().is_some()
}

fn home() -> Option<String> {
    dirs::home_dir().map(|home| home.display().to_string())
}

/// Where the user's newest own session worked, if that folder still exists.
fn last_folder(store: &Store) -> Option<String> {
    store
        .roots()
        .into_iter()
        .filter(|session| tool_client(&session.info.metadata).is_none())
        .map(|session| &session.info.location.directory)
        .find(|folder| Path::new(folder.as_str()).is_dir())
        .cloned()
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
    while let Ok(item) = stream.recv().await {
        let alive = this.update(cx, |state, cx| match item {
            StreamItem::Connected => {
                state.connection = Connection::Live;
                cx.emit(Signal::Connection);
                state.refresh(cx);
                cx.notify();
            }
            StreamItem::Event(event) => state.hear(event, cx),
            StreamItem::Disconnected { reason } => {
                state.tell_words(cx);
                state.connection = Connection::Lost(reason.into());
                state._search = Some(cx.spawn(async move |this, cx| find_again(this, cx).await));
                cx.emit(Signal::Connection);
                cx.notify();
            }
        });
        if alive.is_err() {
            return;
        }
    }
}

/// A restarted service may have a new address or password, which the old stream would never try.
async fn find_again(this: WeakEntity<AppState>, cx: &mut AsyncApp) {
    loop {
        cx.background_executor().timer(SEARCH_EVERY).await;
        let known = this.read_with(cx, |state, _| {
            let known = state.api.as_ref().map(|api| (api.endpoint().url.clone(), api.endpoint().password.clone()));
            known.filter(|_| matches!(state.connection, Connection::Lost(_)))
        });
        let Ok(Some(known)) = known else { return };
        let Ok(Some(found)) = discovery::discover().await else { continue };
        if (found.url, found.password) == known {
            continue;
        }
        this.update(cx, |state, cx| {
            if matches!(state.connection, Connection::Lost(_)) {
                state.connect(cx);
            }
        })
        .ok();
        return;
    }
}

/// Which of the lead's agents finished before the newest message a person wrote by `moment`.
pub(crate) fn finished_earlier(store: &Store, family: &[Id], moment: Millis) -> HashSet<Id> {
    let written = family.first().and_then(|lead| {
        let messages = store.transcript(lead)?.messages.iter().rev();
        let mine = messages.filter(|message| matches!(message.body, MessageBody::User { .. }));
        mine.map(|message| message.time.created).find(|created| *created <= moment)
    });
    let Some(turn) = written else { return HashSet::new() };
    let asks = |id: &Id| {
        store.permissions.iter().any(|ask| ask.session == *id) || store.forms.iter().any(|form| form.session == *id)
    };
    let over = |id: &Id| {
        store.session(id).is_some_and(|session| {
            !session.run.is_live() && !asks(id) && last_active(session, store.transcript(id)) < turn
        })
    };
    family.iter().skip(1).filter(|id| over(id)).cloned().collect()
}

/// The last sign of work from an agent.
fn last_active(
    session: &banyan_client::store::Session,
    transcript: Option<&banyan_client::store::Transcript>,
) -> Millis {
    transcript
        .and_then(|known| known.messages.last())
        .map(|message| message.time.completed.unwrap_or(message.time.created))
        .unwrap_or(session.info.time.updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_does_not_choose_the_folder() {
        let program = Path::new("/Users/me/Programs/BanyanCode/banyancode-desktop");
        let system = Path::new("/Windows");
        let start = |here: &str| chosen(Path::new(here), program, Some(system));
        assert!(start("/work/harbor"));
        assert!(start("/Users/me"));
        assert!(!start("/Users/me/Programs/BanyanCode"));
        assert!(!start("/users/me/programs/banyancode"));
        assert!(!start("/Windows/System32"));
        assert!(!start("/"));
    }

    #[test]
    fn the_last_folder_is_the_newest_own_one_that_exists() {
        let here = std::env::current_dir().unwrap().display().to_string();
        let session = |id: &str, updated: f64, folder: &str, tool: bool| -> SessionInfo {
            let metadata = if tool { serde_json::json!({ "origin": "banyan-mcp" }) } else { serde_json::json!({}) };
            serde_json::from_value(serde_json::json!({
                "id": id, "projectID": "p", "title": id, "metadata": metadata,
                "location": { "directory": folder }, "time": { "created": 1.0, "updated": updated },
            }))
            .unwrap()
        };
        let mut store = Store::default();
        assert_eq!(last_folder(&store), None);
        store.set_sessions(vec![
            session("tool", 9.0, &std::env::temp_dir().display().to_string(), true),
            session("gone", 8.0, "/no/such/folder", false),
            session("mine", 7.0, &here, false),
        ]);
        assert_eq!(last_folder(&store), Some(here));
    }

    #[test]
    fn an_agent_belongs_to_an_earlier_turn_once_a_newer_message_came() {
        let session = |id: &str, parent: Option<&str>, updated: f64| -> SessionInfo {
            serde_json::from_value(serde_json::json!({
                "id": id, "parentID": parent, "projectID": "p", "title": id,
                "location": { "directory": "/w" }, "time": { "created": 1.0, "updated": updated },
            }))
            .unwrap()
        };
        let mut store = Store::default();
        store.set_sessions(vec![
            session("ses_lead", None, 60.0),
            session("ses_old", Some("ses_lead"), 20.0),
            session("ses_new", Some("ses_lead"), 55.0),
        ]);
        let message = |id: &str, created: f64| -> banyan_client::Message {
            serde_json::from_value(serde_json::json!({
                "id": id, "type": "user", "text": "Go on", "time": { "created": created },
            }))
            .unwrap()
        };
        let lead = Id::from("ses_lead");
        store.set_messages(&lead, vec![message("msg_1", 5.0), message("msg_2", 50.0)], None);
        let family = [lead, Id::from("ses_old"), Id::from("ses_new")];
        assert_eq!(finished_earlier(&store, &family, 100.0), HashSet::from([Id::from("ses_old")]));
        // Looking back at the first turn, both were part of it.
        assert!(finished_earlier(&store, &family, 10.0).is_empty());
    }
}

// Needs the toolkit's headless app, which comes with the driver feature.
#[cfg(all(test, feature = "driver"))]
mod app_tests {
    use gpui_kit::{AppContext, TestAppContext};

    use super::*;

    #[gpui_kit::test]
    fn streamed_words_wait_for_a_moment_and_none_is_lost(cx: &mut TestAppContext) {
        let state = cx.update(|cx| {
            crate::settings::Settings::load(cx);
            cx.new(|cx| AppState::new(Source::Demo(None), cx))
        });
        let script: Vec<Event> = demo::script(now()).into_iter().map(|beat| beat.event).collect();
        let word = |event: &Event| event.kind.ends_with(".delta");
        let first = script.iter().zip(&script[1..]).position(|(a, b)| word(a) && word(b)).unwrap();
        state.update(cx, |state, cx| {
            for event in &script[..=first] {
                state.hear(event.clone(), cx);
            }
            assert!(state.words.is_empty(), "the first word shows at once");
            state.hear(script[first + 1].clone(), cx);
            assert_eq!(state.words.len(), 1);
        });
        cx.executor().advance_clock(WORDS_STEP);
        cx.run_until_parked();
        state.update(cx, |state, _| assert!(state.words.is_empty(), "the next step shows the rest"));

        // However the words were gathered, the transcripts end up the same.
        let seed = demo::seed(now());
        let [heard, applied] = [true, false].map(|gather| {
            let state = cx.update(|cx| cx.new(|cx| AppState::new(Source::Demo(None), cx)));
            state.update(cx, |state, cx| {
                state.store = Store::default();
                state.store.set_sessions(seed.sessions.clone());
                for (id, messages) in &seed.messages {
                    state.store.set_messages(id, messages.clone(), None);
                }
                for event in &script {
                    if gather { state.hear(event.clone(), cx) } else { state.apply(event, cx) }
                }
                state.tell_words(cx);
                state.store.transcripts.iter().map(|(id, known)| (id.clone(), format!("{known:?}"))).collect::<Vec<_>>()
            })
        });
        assert!(!heard.is_empty());
        for (heard, applied) in heard.iter().zip(&applied) {
            assert_eq!(heard, applied);
        }
        assert_eq!(heard.len(), applied.len());
    }
}
