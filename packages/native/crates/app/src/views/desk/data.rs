//! What every reading tool shares: the repository, its changes and the open file.
#![allow(dead_code, reason = "a build may carry any set of tools")]

use std::sync::Arc;

use banyan_client::change::FileChange;
use banyan_client::git::{Git, Scope};
use banyan_client::sample::Sample;
use gpui_kit::{Context, Entity, EventEmitter, SharedString, Subscription};

use crate::state::{AppState, Signal, Stage, now};

/// Where the changes come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Source {
    #[default]
    Uncommitted,
    Branch,
    Session,
}

impl Source {
    pub const ALL: [(Self, &'static str); 3] =
        [(Self::Uncommitted, "Not committed"), (Self::Branch, "This branch"), (Self::Session, "This session")];
}

#[derive(Clone, Debug, PartialEq)]
pub enum Load {
    Waiting,
    Loading,
    Ready,
    Failed(SharedString),
}

/// Tools subscribe to this and ignore what they do not show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeskEvent {
    /// `changes`, `git` or `load` is new. Sent after every reload, also when nothing differs.
    Changes,
    /// `file` or `line` moved.
    File,
}

pub struct Desk {
    pub state: Entity<AppState>,
    pub source: Source,
    pub load: Load,
    /// The repository being read. In the demo it is a sample made on disk.
    pub git: Option<Git>,
    pub changes: Arc<Vec<FileChange>>,
    /// The file every tool looks at, relative to the repository.
    pub file: Option<String>,
    /// One-based line in the new file, when a tool pointed at one.
    pub line: Option<u32>,
    /// The other worktree of the sample, stopped in a merge. Only in the demo.
    pub sample: Option<Arc<Sample>>,
    generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DeskEvent> for Desk {}

impl Desk {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Stage if this.visible(cx) => this.reload(cx),
                Signal::Active | Signal::Connection => {
                    this.load = Load::Waiting;
                    if this.visible(cx) {
                        this.reload(cx);
                    }
                }
                _ => {}
            }),
            cx.on_app_quit(|this, _| {
                this.sample = None;
                async {}
            }),
        ];
        Self {
            state,
            source: Source::default(),
            load: Load::Waiting,
            git: None,
            changes: Arc::default(),
            file: None,
            line: None,
            sample: None,
            generation: 0,
            _subscriptions: subscriptions,
        }
    }

    pub fn visible(&self, cx: &gpui_kit::App) -> bool {
        self.state.read(cx).stage == Stage::Desk
    }

    pub fn change(&self, path: &str) -> Option<&FileChange> {
        self.changes.iter().find(|change| change.path == path)
    }

    /// Makes a file the one every tool looks at.
    pub fn open(&mut self, path: impl Into<String>, line: Option<u32>, cx: &mut Context<Self>) {
        let path = path.into();
        if self.file.as_ref() == Some(&path) && self.line == line {
            return;
        }
        self.file = Some(path);
        self.line = line;
        cx.emit(DeskEvent::File);
        cx.notify();
    }

    pub fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.source != source {
            self.source = source;
            self.reload(cx);
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let state = self.state.read(cx);
        let demo = state.demo.is_some();
        let directory = state.directory.clone();
        let session = match (&state.api, &state.active, self.source) {
            (Some(api), Some(id), Source::Session) => Some(api.session_diff(id, None, None, None)),
            (_, _, Source::Session) if !demo => {
                return self.fail("Open a session to see what it changed.".into(), cx);
            }
            _ => None,
        };
        // The sample stands for what the demo's session did.
        let scope = if self.source == Source::Branch { Scope::Branch } else { Scope::Uncommitted };
        let sample = self.sample.clone();
        self.load = Load::Loading;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let session = match session {
                Some(request) => Some(request.await.map_err(|error| error.to_string())),
                None => None,
            };
            let found = cx
                .background_executor()
                .spawn(async move {
                    let sample = match sample {
                        None if demo => Some(Arc::new(Sample::make(now())?)),
                        known => known,
                    };
                    let git = match &sample {
                        Some(sample) => Git::open(sample.repo())?,
                        None => Git::open(&directory)?,
                    };
                    let changes = match session {
                        Some(diffs) => diffs?.iter().map(FileChange::from_server).collect(),
                        None => git.changes(scope)?,
                    };
                    Ok::<_, String>((sample, git, changes))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match found {
                    Ok((sample, git, changes)) => {
                        this.sample = sample;
                        this.git = Some(git);
                        this.install(changes, cx);
                    }
                    Err(error) => this.fail(error.into(), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn install(&mut self, changes: Vec<FileChange>, cx: &mut Context<Self>) {
        self.load = Load::Ready;
        if *self.changes != changes {
            self.changes = Arc::new(changes);
        }
        if self.file.is_none() {
            self.file = self.changes.first().map(|change| change.path.clone());
        }
        cx.emit(DeskEvent::Changes);
        cx.notify();
    }

    fn fail(&mut self, why: SharedString, cx: &mut Context<Self>) {
        self.load = Load::Failed(why);
        self.git = None;
        self.changes = Arc::default();
        cx.emit(DeskEvent::Changes);
        cx.notify();
    }
}
