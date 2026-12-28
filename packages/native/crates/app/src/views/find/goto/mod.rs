//! Go to anything: one field over the project's files and symbols, the agents and the sessions.

mod data;
mod preview;
mod rank;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use banyan_client::{Change, Id, Millis, Place};
use gpui_kit::component::input::MoveDown;
use gpui_kit::component::{WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Div, Entity, KeyBinding, Role, SharedString, Stateful, Subscription, Task,
    WeakEntity, Window, actions, div, px,
};

use self::data::{Activity, Code, Touch, Visits};
use self::preview::Text;
use self::rank::{Corpus, Item, Kind, Query, Ranked, Scorer};
use super::picker::{Picker, Row, Source, ranges};
use super::{Feature, Reach};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;

actions!(banyan_find, [GoToAnything]);

const KEY: &str = if cfg!(target_os = "macos") { "cmd-p" } else { "ctrl-p" };
const MAIN: &str = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };

pub const FEATURE: Feature = Feature {
    id: "goto",
    label: "Go to anything",
    line: "One field for files, symbols, agents and sessions, with a preview. It learns what you open.",
    action: || Box::new(GoToAnything),
    keys: |cx| cx.bind_keys([KeyBinding::new(KEY, GoToAnything, None)]),
    make: |reach, _, cx| cx.new(|cx| Goto::new(reach, cx)).into(),
    listen,
};

fn listen(root: Stateful<Div>, view: &AnyView) -> Stateful<Div> {
    let Ok(goto) = view.clone().downcast::<Goto>() else { return root };
    root.on_action(move |_: &GoToAnything, window, cx| open(&goto, window, cx))
}

/// Rows a search shows. Past this, typing one more letter is quicker than scrolling.
const LIMIT: usize = 100;
/// Up to this many things are ranked at once. It takes a few milliseconds, so the list never lags behind.
const AT_ONCE: usize = 8_000;
/// Files the code graph may not know are asked for after a pause in typing.
const PAUSE: Duration = Duration::from_millis(120);
/// What agents do right now is read again at most this often while the list is open.
const SETTLE: Duration = Duration::from_millis(400);
/// A graph older than this is read again on the next use, and sooner once files have changed.
const OLD: Duration = Duration::from_secs(600);
const CHANGED: Duration = Duration::from_secs(45);
/// Folders whose graph stays in memory.
const FOLDERS: usize = 3;

/// What stays between two uses: the code graphs and what was opened.
pub struct Goto {
    reach: Reach,
    graphs: Vec<Graph>,
    visits: Visits,
    open: Option<WeakEntity<Picker<Finder>>>,
    _loading: Task<()>,
    _saving: Task<()>,
    _subscription: Subscription,
}

struct Graph {
    folder: String,
    code: Option<Arc<Code>>,
    state: Load,
    read: Instant,
    /// Files changed since it was read.
    stale: bool,
    _task: Option<Task<()>>,
}

#[derive(Clone, PartialEq)]
enum Load {
    Loading,
    Ready,
    Missing,
    Failed(SharedString),
}

impl Render for Goto {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Goto {
    fn new(reach: Reach, cx: &mut Context<Self>) -> Self {
        let loading = match Visits::path() {
            Some(path) => {
                let read = cx.background_executor().spawn(async move { Visits::load(&path) });
                cx.spawn(async move |this, cx| {
                    let visits = read.await;
                    this.update(cx, |this, _| this.visits = visits).ok();
                })
            }
            None => Task::ready(()),
        };
        let subscription = cx.subscribe(&reach.state, |this: &mut Self, state, signal, cx| {
            if matches!(signal, Signal::Store(Change::Files)) {
                let folder = &state.read(cx).directory;
                this.graphs.iter_mut().filter(|graph| graph.folder == *folder).for_each(|graph| graph.stale = true);
            }
        });
        Self {
            reach,
            graphs: Vec::new(),
            visits: Visits::default(),
            open: None,
            _loading: loading,
            _saving: Task::ready(()),
            _subscription: subscription,
        }
    }

    fn graph(&self, folder: &str) -> Option<&Graph> {
        self.graphs.iter().find(|graph| graph.folder == folder)
    }

    /// Reads the folder's code graph unless a recent copy is at hand. The old copy serves until the new one is in.
    fn read_graph(&mut self, folder: &str, cx: &mut Context<Self>) {
        let known = self.graphs.iter().position(|graph| graph.folder == folder).map(|ix| self.graphs.remove(ix));
        if let Some(graph) = known {
            let age = graph.read.elapsed();
            let fresh = match graph.state {
                Load::Loading => true,
                Load::Ready => age < OLD && !(graph.stale && age > CHANGED),
                Load::Missing | Load::Failed(_) => false,
            };
            let code = graph.code.clone();
            if fresh {
                return self.graphs.insert(0, graph);
            }
            return self.fetch(folder, code, cx);
        }
        self.fetch(folder, None, cx);
    }

    fn fetch(&mut self, folder: &str, code: Option<Arc<Code>>, cx: &mut Context<Self>) {
        let mut graph = Graph {
            folder: folder.to_owned(),
            state: if code.is_some() { Load::Ready } else { Load::Loading },
            code,
            read: Instant::now(),
            stale: false,
            _task: None,
        };
        let state = self.reach.state.read(cx);
        if let Some(demo) = &state.demo {
            graph.code = Some(Arc::new(Code::build(&demo.files, &demo.nodes, Some(&demo.edges))));
            graph.state = Load::Ready;
        } else if let Some(api) = state.api.clone() {
            let (name, executor) = (folder.to_owned(), cx.background_executor().clone());
            graph._task = Some(cx.spawn(async move |this, cx| {
                let read = match api.graph_files(&name).await {
                    Ok(files) if files.is_empty() => Err(Load::Missing),
                    Ok(files) => {
                        // Without symbols the files are still worth searching.
                        let nodes = api.graph_nodes(&name, usize::MAX).await.unwrap_or_default();
                        Ok(executor.spawn(async move { Arc::new(Code::build(&files, &nodes, None)) }).await)
                    }
                    // A service that answers for its graph but has none was never asked to build one.
                    Err(error) => Err(match api.graph_status(&name).await {
                        Ok(_) => Load::Missing,
                        Err(_) => Load::Failed(error.to_string().into()),
                    }),
                };
                this.update(cx, |this, cx| {
                    let Some(graph) = this.graphs.iter_mut().find(|graph| graph.folder == name) else { return };
                    match read {
                        Ok(code) => (graph.code, graph.state) = (Some(code), Load::Ready),
                        Err(state) => graph.state = state,
                    }
                    cx.notify();
                })
                .ok();
            }));
        } else {
            graph.state = Load::Failed("the service is not connected".into());
        }
        self.graphs.insert(0, graph);
        self.graphs.truncate(FOLDERS);
    }

    fn visited(&mut self, folder: &str, key: String, cx: &mut Context<Self>) {
        self.visits.add(folder, key, now());
        let (Some(path), visits) = (Visits::path(), self.visits.clone()) else { return };
        self._saving = cx.background_executor().spawn(async move { visits.save(&path) });
    }
}

fn open(goto: &Entity<Goto>, window: &mut Window, cx: &mut App) {
    // Pressed again while it is open, the shortcut steps down the list.
    let shown = goto.read(cx).open.as_ref().is_some_and(|picker| picker.upgrade().is_some());
    if shown && window.has_active_dialog(cx) {
        return window.dispatch_action(Box::new(MoveDown), cx);
    }
    let folder = goto.read(cx).reach.state.read(cx).directory.clone();
    goto.update(cx, |goto, cx| goto.read_graph(&folder, cx));
    let state = goto.read(cx).reach.state.clone();
    let finder = Finder::new(goto.clone(), state.clone(), folder, cx);
    let picker = Picker::open(finder, "", window, cx);
    picker.update(cx, |picker, cx| {
        let graph = cx.observe_in(goto, window, |picker, _, window, cx| {
            picker.source.gather(cx);
            picker.refresh(window, cx);
        });
        let live = cx.subscribe_in(&state, window, |picker, _, signal, window, cx| {
            if matches!(signal, Signal::Store(_) | Signal::Playhead) {
                picker.source.follow(window, cx);
            }
        });
        picker.source.subscriptions = vec![graph, live];
    });
    goto.update(cx, |goto, _| goto.open = Some(picker.downgrade()));
}

/// Where a row leads.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    File(String),
    Symbol { path: String, name: String },
    Agent(Id),
    Session(Id),
}

impl Target {
    /// What the visits remember.
    fn key(&self) -> String {
        match self {
            Self::File(path) => format!("file:{path}"),
            Self::Symbol { path, name } => format!("symbol:{path}#{name}"),
            Self::Agent(id) => format!("agent:{id}"),
            Self::Session(id) => format!("session:{id}"),
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        let (kind, rest) = key.split_once(':')?;
        Some(match kind {
            "file" => Self::File(rest.to_owned()),
            "symbol" => {
                let (path, name) = rest.rsplit_once('#')?;
                Self::Symbol { path: path.to_owned(), name: name.to_owned() }
            }
            "agent" => Self::Agent(rest.into()),
            "session" => Self::Session(rest.into()),
            _ => return None,
        })
    }

    fn file(&self) -> Option<&str> {
        match self {
            Self::File(path) | Self::Symbol { path, .. } => Some(path),
            Self::Agent(_) | Self::Session(_) => None,
        }
    }
}

/// The list while it is open.
struct Finder {
    goto: Entity<Goto>,
    state: Entity<AppState>,
    folder: String,
    code: Arc<Code>,
    corpus: Arc<Corpus>,
    /// Where the corpus's own part leads: files without a graph, agents and sessions.
    targets: Vec<Target>,
    activity: Activity,
    /// Files the service found that the graph does not know.
    found: Vec<String>,
    query: Query,
    ranked: Ranked,
    /// What `ranked` answers, and with which version of the corpus.
    answered: Option<(Query, usize)>,
    version: usize,
    stop: Arc<AtomicBool>,
    ranking: Option<Task<()>>,
    searching: Option<Task<()>>,
    following: Option<Task<()>>,
    /// One for each row. A section title leads nowhere.
    rows: Vec<Option<u32>>,
    /// The row the preview shows, for the hint line below it.
    shown: Option<u32>,
    texts: Vec<(String, Text)>,
    reading: Option<Task<()>>,
    subscriptions: Vec<Subscription>,
}

impl Finder {
    fn new(goto: Entity<Goto>, state: Entity<AppState>, folder: String, cx: &App) -> Self {
        let mut this = Self {
            goto,
            state,
            folder,
            code: Arc::default(),
            corpus: Arc::default(),
            targets: Vec::new(),
            activity: Activity::default(),
            found: Vec::new(),
            query: Query::default(),
            ranked: Ranked::default(),
            answered: None,
            version: 0,
            stop: Arc::default(),
            ranking: None,
            searching: None,
            following: None,
            rows: Vec::new(),
            shown: None,
            texts: Vec::new(),
            reading: None,
            subscriptions: Vec::new(),
        };
        this.gather(cx);
        this
    }

    fn load(&self, cx: &App) -> Load {
        self.goto.read(cx).graph(&self.folder).map_or(Load::Loading, |graph| graph.state.clone())
    }

    fn read_activity(&mut self, cx: &App) {
        let state = self.state.read(cx);
        self.activity = data::activity(&state.store, &state.family(), &self.folder, state.moment());
    }

    /// Lists everything there is to go to and what lifts it.
    fn gather(&mut self, cx: &App) {
        self.read_activity(cx);
        let goto = self.goto.read(cx);
        let state = self.state.read(cx);
        self.code = goto.graph(&self.folder).and_then(|graph| graph.code.clone()).unwrap_or_default();
        let (time, moment) = (now(), state.moment());
        let mut corpus = Corpus { code: self.code.items.clone(), ..Corpus::default() };
        let mut targets = Vec::new();
        let mut paths: Vec<&String> = self.activity.keys().chain(&self.found).collect();
        paths.sort_unstable();
        paths.dedup();
        for path in paths.into_iter().filter(|path| self.code.file(path).is_none()) {
            corpus.rest.push(Item::file(path));
            targets.push(Target::File(path.clone()));
        }
        let family = state.family();
        let mut agents: Vec<_> = state
            .store
            .sessions
            .values()
            .filter(|session| session.info.parent.is_some() && session.info.time.archived.is_none())
            .collect();
        agents.sort_by(|a, b| b.info.time.updated.total_cmp(&a.info.time.updated));
        agents.sort_by_key(|session| !family.contains(&session.info.id));
        for session in agents {
            let mut item =
                Item::new(Kind::Agent, preview::title(session), session.info.agent.as_deref().unwrap_or("agent"));
            item.weight = i32::from(family.contains(&session.info.id));
            let lift = 80 * item.weight + if session.run.is_live() { 20 } else { 0 };
            corpus.lifts.insert(corpus.len() as u32, lift);
            corpus.rest.push(item);
            targets.push(Target::Agent(session.info.id.clone()));
        }
        for session in state.store.roots() {
            corpus.rest.push(Item::new(Kind::Session, preview::title(session), preview::folder(session)));
            targets.push(Target::Session(session.info.id.clone()));
        }
        self.targets = targets;
        for (path, touches) in &self.activity {
            let Some(ix) = self.find(&Target::File(path.clone())) else { continue };
            let lift = touches
                .iter()
                .map(|touch| {
                    let edit = touch.edited.map_or(0, |at| rank::touched(true, moment - at));
                    edit.max(touch.read.map_or(0, |at| rank::touched(false, moment - at)))
                })
                .max()
                .unwrap_or(0);
            *corpus.lifts.entry(ix).or_default() += lift;
            // Working on a file makes its symbols a little more likely too.
            let symbols = self.code.files.get(ix as usize).map_or(0..0, |file| file.symbols.clone());
            for symbol in symbols {
                corpus.lifts.insert((self.code.files.len() + symbol) as u32, lift / 2);
            }
        }
        for visit in goto.visits.of(&self.folder) {
            let Some(ix) = Target::from_key(&visit.key).and_then(|target| self.find(&target)) else { continue };
            *corpus.lifts.entry(ix).or_default() += rank::opened(&visit.at, time);
        }
        self.corpus = Arc::new(corpus);
        self.version += 1;
    }

    fn find(&self, target: &Target) -> Option<u32> {
        let own =
            || self.targets.iter().position(|known| known == target).map(|ix| (self.code.items.len() + ix) as u32);
        match target {
            Target::File(path) => self.code.file(path).or_else(own),
            Target::Symbol { path, name } => self.code.symbol(path, name),
            Target::Agent(_) | Target::Session(_) => own(),
        }
    }

    fn target(&self, ix: u32) -> Option<Target> {
        if let Some(file) = self.code.files.get(ix as usize) {
            return Some(Target::File(file.path.clone()));
        }
        if let Some(symbol) = self.code.symbol_at(ix) {
            let path = self.code.files[symbol.file as usize].path.clone();
            return Some(Target::Symbol { path, name: symbol.name.clone() });
        }
        self.targets.get((ix as usize).checked_sub(self.code.items.len())?).cloned()
    }

    /// Keeps the notes on who does what up to date. The order stays as it is, so nothing moves under the cursor.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        if self.following.is_some() {
            return;
        }
        self.following = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update_in(cx, |picker, window, cx| {
                picker.source.following = None;
                picker.source.read_activity(cx);
                picker.refresh(window, cx);
            })
            .ok();
        }));
    }

    /// Ranks for the query: at once when that is quick, else on another thread with the old list still showing.
    fn answer(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let wanted = (self.query.clone(), self.version);
        if self.answered.as_ref() == Some(&wanted) {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        if self.corpus.len() <= AT_ONCE {
            self.settle();
            return;
        }
        let (corpus, stop, query) = (self.corpus.clone(), self.stop.clone(), self.query.clone());
        let work = cx.background_executor().spawn(async move { corpus.rank(&query, LIMIT, &stop) });
        self.ranking = Some(cx.spawn_in(window, async move |this, cx| {
            let Some(ranked) = work.await else { return };
            this.update_in(cx, |picker, window, cx| {
                picker.source.ranked = ranked;
                picker.source.answered = Some(wanted);
                picker.source.ranking = None;
                picker.refresh(window, cx);
            })
            .ok();
        }));
    }

    fn settle(&mut self) {
        self.ranking = None;
        self.ranked = self.corpus.rank(&self.query, LIMIT, &AtomicBool::new(false)).unwrap_or_default();
        self.answered = Some((self.query.clone(), self.version));
    }

    /// Asks the service for files by name, for those the graph does not know.
    fn look_on_disk(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        self.searching = None;
        let wanted = self.query.text.clone();
        let files = self.query.kind.is_none_or(|kind| kind == Kind::File);
        if wanted.is_empty() || !files || self.state.read(cx).api.is_none() {
            return;
        }
        self.searching = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let request = this.update(cx, |picker, cx| {
                let source = &picker.source;
                source.state.read(cx).api.as_ref().map(|api| api.fs_find(&source.folder, &wanted, 40))
            });
            let Ok(Some(request)) = request else { return };
            // The graph's files are still listed when this fails, so it is not worth a message.
            let Ok(entries) = request.await else { return };
            this.update_in(cx, |picker, window, cx| {
                let source = &mut picker.source;
                let mut found: Vec<String> = entries
                    .into_iter()
                    .filter(|entry| entry.kind != "directory")
                    .map(|entry| data::inside(&entry.path, &source.folder))
                    .filter(|path| source.code.file(path).is_none())
                    .collect();
                found.sort_unstable();
                if found == source.found {
                    return;
                }
                source.found = found;
                source.gather(cx);
                picker.refresh(window, cx);
            })
            .ok();
        }));
    }

    /// Before anything is typed: what was opened, what agents work on, and who they are.
    fn resting(&self, cx: &App) -> Vec<(&'static str, Vec<u32>)> {
        let state = self.state.read(cx);
        let mut taken = Vec::new();
        let mut take = |title, from: &mut dyn Iterator<Item = u32>, most: usize| {
            let rows: Vec<u32> = from.filter(|ix| !taken.contains(ix)).take(most).collect();
            taken.extend(&rows);
            (title, rows)
        };
        let goto = self.goto.read(cx);
        let mut opened =
            goto.visits.of(&self.folder).iter().filter_map(|visit| self.find(&Target::from_key(&visit.key)?));
        let mut touched: Vec<(Millis, &String)> =
            self.activity.iter().map(|(path, touches)| (touches.first().map_or(0.0, Touch::last), path)).collect();
        touched.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let mut touched = touched.into_iter().filter_map(|(_, path)| self.find(&Target::File(path.clone())));
        let family = state.family();
        let mut agents = family.iter().skip(1).filter_map(|id| self.find(&Target::Agent(id.clone())));
        let mut sessions = state
            .store
            .roots()
            .into_iter()
            .filter(|session| state.active.as_ref() != Some(&session.info.id))
            .filter_map(|session| self.find(&Target::Session(session.info.id.clone())));
        vec![
            take("Opened here before", &mut opened, 5),
            take("Agents worked on these", &mut touched, 6),
            take("Agents in this session", &mut agents, 6),
            take("Sessions", &mut sessions, 5),
        ]
    }

    fn row(&self, ix: u32, scorer: &mut Scorer, moment: Millis, cx: &App) -> Row {
        let p = Palette::of(cx);
        let (Some(item), Some(target)) = (self.corpus.get(ix), self.target(ix)) else { return Row::default() };
        let marks = scorer.marks(item);
        let store = &self.state.read(cx).store;
        let mut row = Row {
            label: item.name.clone().into(),
            marks: ranges(&item.name, &marks.name),
            detail: item.place.clone().into(),
            detail_marks: ranges(&item.place, &marks.place),
            ..Row::default()
        };
        match &target {
            Target::File(path) => {
                let touch = self.activity.get(path).and_then(|touches| touches.first());
                row.dot =
                    Some(touch.map_or(p.line_strong, |touch| if touch.edited.is_some() { p.leaf } else { p.sky }));
                row.side = touch.map_or("File".into(), |touch| preview::did(touch, moment).into());
                if item.place.is_empty() {
                    row.detail = "In the project folder".into();
                }
            }
            Target::Symbol { .. } => {
                let Some(symbol) = self.code.symbol_at(ix) else { return row };
                row.dot = Some(p.violet);
                row.detail = format!("{}:{}", item.place, symbol.start).into();
                row.side = preview::kind(&symbol.kind).into();
            }
            Target::Agent(id) => {
                let Some(session) = store.session(id) else { return row };
                row.dot = Some(p.run(session.run));
                let lead = store.root_of(id).map(preview::title).unwrap_or_default();
                row.detail = format!("{}, for {lead}", item.place).into();
                row.side = preview::doing(store, session).into();
            }
            Target::Session(id) => {
                let Some(session) = store.session(id) else { return row };
                row.dot = Some(if session.run.is_live() { p.run(session.run) } else { p.wood });
                let open = self.state.read(cx).active.as_ref() == Some(id);
                row.side = if open { "Open now".into() } else { preview::ago(session.info.time.updated, now()).into() };
                row.detail = match store.children(id).len() {
                    0 => format!("{}, session", item.place).into(),
                    1 => format!("{}, session with 1 agent", item.place).into(),
                    count => format!("{}, session with {count} agents", item.place).into(),
                };
            }
        }
        row
    }

    fn chip(&self, kind: Option<Kind>, cx: &mut Context<Picker<Self>>) -> impl IntoElement + use<> {
        let p = Palette::of(cx);
        let counts = self.ranked.counts;
        let (label, count, tip) = match kind {
            None => ("All", counts.iter().sum(), "Everything".to_owned()),
            Some(kind) => (
                kind.plural(),
                counts[kind as usize],
                format!("Only {}. Or type {} first", kind.plural().to_lowercase(), kind.prefix()),
            ),
        };
        let on = self.query.kind == kind;
        h_flex()
            .id(SharedString::from(format!("goto-kind-{label}")))
            .role(Role::RadioButton)
            .aria_label(tip.clone())
            .aria_selected(on)
            .tab_index(0)
            .h(px(26.))
            .px_2()
            .gap(px(6.))
            .rounded(px(7.))
            .border_1()
            .border_color(if on { p.line_strong } else { p.line })
            .when(on, |chip| chip.bg(p.lifted))
            .text_xs()
            .text_color(if on { p.text } else { p.muted })
            .cursor_pointer()
            .hover(|chip| chip.bg(p.lifted))
            .focus_visible(|chip| chip.border_color(p.lime))
            .children(kind.map(|kind| div().text_color(p.faint).child(kind.prefix().to_string())))
            .child(label)
            .child(div().text_color(p.faint).child(thousands(count)))
            .on_click(cx.listener(move |picker, _, window, cx| {
                let typed = Query::with_kind(&picker.query(cx), kind);
                picker.input.update(cx, |input, cx| {
                    input.replace_all(typed, window, cx);
                    input.focus(window, cx);
                });
            }))
    }
}

/// `12,480`.
fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

impl Source for Finder {
    fn placeholder(&self) -> SharedString {
        "Go to a file, symbol, agent or session".into()
    }

    fn rows(&mut self, query: &str, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Vec<Row> {
        let query = Query::parse(query);
        if query.text != self.query.text || query.kind != self.query.kind {
            self.query = query;
            self.look_on_disk(window, cx);
        } else {
            self.query = query;
        }
        self.answer(window, cx);
        let mut scorer = Scorer::new(&self.query);
        let moment = self.state.read(cx).moment();
        if !self.query.text.is_empty() || self.query.kind.is_some() {
            self.rows = self.ranked.hits.iter().map(|hit| Some(hit.ix)).collect();
            return self.ranked.hits.iter().map(|hit| self.row(hit.ix, &mut scorer, moment, cx)).collect();
        }
        let mut rows = Vec::new();
        let mut leads = Vec::new();
        for (title, found) in self.resting(cx) {
            if found.is_empty() {
                continue;
            }
            rows.push(Row { header: true, label: title.into(), ..Row::default() });
            leads.push(None);
            rows.extend(found.iter().map(|&ix| self.row(ix, &mut scorer, moment, cx)));
            leads.extend(found.into_iter().map(Some));
        }
        self.rows = leads;
        rows
    }

    fn pick(&mut self, ix: usize, second: bool, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let mut picked = self.rows.get(ix).copied().flatten();
        // Enter came before the list caught up with the last letter, so the best match for all of it counts.
        if self.ranking.is_some() && ix == 0 {
            self.settle();
            picked = self.ranked.hits.first().map(|hit| hit.ix);
        }
        let Some(target) = picked.and_then(|ix| self.target(ix)) else { return };
        let (reach, folder) = (self.goto.read(cx).reach.clone(), self.folder.clone());
        self.goto.update(cx, |goto, cx| goto.visited(&folder, target.key(), cx));
        let mention = second || target.file().is_some_and(|path| self.code.file(path).is_none());
        // The closing dialog gives the focus back first.
        window.defer(cx, move |_, cx| match target {
            Target::Agent(id) | Target::Session(id) => reach.go(Place::session(id), cx),
            Target::File(path) if !mention => reach.go(Place::file(path), cx),
            Target::Symbol { path, .. } if !mention => reach.go(Place::file(path), cx),
            Target::File(path) => ask(&reach, &path, cx),
            Target::Symbol { path, name } => ask(&reach, &format!("{path} {name}"), cx),
        });
    }

    fn preview(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let ix = self.rows.get(ix).copied().flatten()?;
        self.shown = Some(ix);
        self.show(ix, window, cx)
    }

    fn has_preview(&self) -> bool {
        true
    }

    fn above(&mut self, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        // Set again by the preview, which a narrow window leaves out.
        self.shown = None;
        let p = Palette::of(cx);
        let note = match self.load(cx) {
            Load::Ready => None,
            Load::Loading => Some((p.faint, "Reading the code graph.".into())),
            Load::Missing => Some((p.amber, "No code graph yet, so symbols are missing.".into())),
            Load::Failed(why) => {
                Some((p.coral, format!("The code graph could not be read, so symbols are missing: {why}.")))
            }
        };
        let mut chips = h_flex().gap(px(6.)).flex_wrap().child(self.chip(None, cx));
        for kind in Kind::ALL {
            chips = chips.child(self.chip(Some(kind), cx));
        }
        Some(
            v_flex()
                .gap_1()
                .child(chips)
                .children(note.map(|(tone, text)| div().px_1().text_xs().text_color(tone).child(text)))
                .into_any_element(),
        )
    }

    fn hint(&self, _: &App) -> SharedString {
        let Some(target) = self.shown.and_then(|ix| self.target(ix)) else {
            return format!("Enter goes there. {MAIN}-enter mentions a file or symbol in the prompt.").into();
        };
        match target {
            Target::Agent(_) => "Enter shows this agent and its chat.".into(),
            Target::Session(_) => "Enter opens this session.".into(),
            Target::File(path) if self.code.file(&path).is_none() => {
                "This file is not on the code map. Enter mentions it in the prompt.".into()
            }
            Target::File(_) => {
                format!("Enter shows this file on the code map. {MAIN}-enter mentions it in the prompt.").into()
            }
            Target::Symbol { .. } => {
                format!("Enter shows its file on the code map. {MAIN}-enter mentions it in the prompt.").into()
            }
        }
    }

    fn empty(&self, query: &str) -> SharedString {
        if self.ranking.is_some() {
            return "Looking.".into();
        }
        if query.is_empty() {
            return "Type the start of a name, or initials such as bs for berth-search.".into();
        }
        "Nothing matches.".into()
    }
}

/// Mentions something in the prompt, with the chat in sight.
fn ask(reach: &Reach, what: &str, cx: &mut App) {
    Settings::change(cx, |s| s.show_chat = true);
    reach.state.update(cx, |state, cx| state.ask(what, cx));
}
