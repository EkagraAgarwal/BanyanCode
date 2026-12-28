//! The code graph and the git history of the open project, loaded once and shared by every lab view.

use std::rc::Rc;

use banyan_client::lab::atlas::Atlas;
use banyan_client::lab::history::{self, History};
use banyan_scene::graph::{EdgeInput, FileInput, Graph};
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Task};

use crate::state::{AppState, Signal, now};

/// Enough for years of work in most projects, and still read in about a second.
const COMMITS: usize = 5_000;

pub enum Load<T> {
    Idle,
    Loading,
    Ready(Rc<T>),
    /// The project has none.
    Empty,
    Failed(SharedString),
}

impl<T> Clone for Load<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Idle => Self::Idle,
            Self::Loading => Self::Loading,
            Self::Ready(value) => Self::Ready(value.clone()),
            Self::Empty => Self::Empty,
            Self::Failed(reason) => Self::Failed(reason.clone()),
        }
    }
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&Rc<T>> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }
}

/// The code graph with a place for every file, the same places in every lab view.
pub struct Town {
    pub atlas: Atlas,
    pub graph: Graph,
    /// Layout node of each atlas file.
    pub node: Vec<u32>,
    /// Atlas file of each layout node.
    pub file: Vec<u32>,
}

impl Town {
    pub fn new(atlas: Atlas) -> Self {
        let files = atlas.files.iter().map(|file| FileInput {
            path: file.path.clone(),
            language: file.language.clone(),
            symbols: file.symbols.len() as u32,
            size: file.bytes as f32,
        });
        let edges = atlas.links.iter().map(|link| EdgeInput { from: link.from, to: link.to, weight: link.weight });
        let graph = Graph::layout(files.collect(), edges.collect(), 2);
        let node: Vec<u32> = atlas.files.iter().map(|file| graph.index_of(&file.path).unwrap_or(0)).collect();
        let mut file = vec![0; graph.nodes.len()];
        for (ix, node) in node.iter().enumerate() {
            if let Some(slot) = file.get_mut(*node as usize) {
                *slot = ix as u32;
            }
        }
        Self { atlas, graph, node, file }
    }

    /// The atlas file a path from a transcript means.
    pub fn file_at(&self, path: &str) -> Option<u32> {
        self.graph.index_of(path).and_then(|node| self.file.get(node as usize).copied())
    }
}

pub struct Library {
    state: Entity<AppState>,
    directory: String,
    town: Load<Town>,
    history: Load<History>,
    _town_task: Option<Task<()>>,
    _history_task: Option<Task<()>>,
    _subscription: Subscription,
}

impl Library {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&state, |library, state, signal, cx| {
            let moved = state.read(cx).directory != library.directory;
            if matches!(signal, Signal::Active | Signal::Connection) && moved {
                library.directory = state.read(cx).directory.clone();
                library.forget(cx);
            }
        });
        Self {
            directory: state.read(cx).directory.clone(),
            state,
            town: Load::Idle,
            history: Load::Idle,
            _town_task: None,
            _history_task: None,
            _subscription: subscription,
        }
    }

    /// Drops what is loaded; views that still show it ask again.
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        (self.town, self.history) = (Load::Idle, Load::Idle);
        (self._town_task, self._history_task) = (None, None);
        cx.notify();
    }

    /// The files and their places. The first call starts loading; observe the library for the answer.
    pub fn town(&mut self, cx: &mut Context<Self>) -> Load<Town> {
        if matches!(self.town, Load::Idle) {
            self.load_town(false, cx);
        }
        self.town.clone()
    }

    /// Asks the service to build the code graph, then loads it.
    pub fn build_town(&mut self, cx: &mut Context<Self>) {
        self.load_town(true, cx);
        cx.notify();
    }

    fn load_town(&mut self, build: bool, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (seed, api) = (state.demo.clone(), state.api.clone());
        if seed.is_none() && api.is_none() {
            return;
        }
        let directory = self.directory.clone();
        self.town = Load::Loading;
        self._town_task = Some(cx.spawn(async move |this, cx| {
            let atlas = match (seed, api) {
                (Some(seed), _) => Ok(Atlas::from_wire(seed.files.clone(), seed.nodes.clone(), seed.edges.clone())),
                (None, Some(api)) => {
                    let built = if build { api.graph_build(&directory).await } else { Ok(()) };
                    match built {
                        Ok(()) => Atlas::fetch(&api, &directory).await,
                        Err(error) => Err(error),
                    }
                }
                (None, None) => return,
            };
            let town = match atlas {
                Ok(atlas) if atlas.files.is_empty() => Load::Empty,
                Ok(atlas) => {
                    let town = cx.background_executor().spawn(async move { Town::new(atlas) }).await;
                    Load::Ready(Rc::new(town))
                }
                Err(error) => Load::Failed(error.to_string().into()),
            };
            this.update(cx, |library, cx| {
                library.town = town;
                cx.notify();
            })
            .ok();
        }));
    }

    /// The commits of the project, read from the folder on this machine. Works like [`Self::town`].
    pub fn history(&mut self, cx: &mut Context<Self>) -> Load<History> {
        if matches!(self.history, Load::Idle) {
            self.load_history(cx);
        }
        self.history.clone()
    }

    fn load_history(&mut self, cx: &mut Context<Self>) {
        let seed = self.state.read(cx).demo.clone();
        let directory = self.directory.clone();
        self.history = Load::Loading;
        self._history_task = Some(cx.spawn(async move |this, cx| {
            let read = match seed {
                Some(seed) => Ok(history::demo(&seed.files, now())),
                None => History::load(&directory, COMMITS).await,
            };
            let history = match read {
                Ok(history) if history.commits.is_empty() => Load::Empty,
                Ok(history) => Load::Ready(Rc::new(history)),
                Err(error) => Load::Failed(error.to_string().into()),
            };
            this.update(cx, |library, cx| {
                library.history = history;
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn is_demo(&self, cx: &App) -> bool {
        self.state.read(cx).demo.is_some()
    }
}
