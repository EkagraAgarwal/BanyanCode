//! Runs a lens's work off the UI thread and keeps its last answer.

// Each lens uses its own share of this, and lenses are merged one at a time.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use banyan_client::api::{Api, SessionQuery};
use banyan_client::insight::case::{Case, Record};
use banyan_client::insight::sample;
use banyan_client::{Change, Id, Millis, SessionInfo};
use futures::StreamExt;
use gpui_kit::{App, AppContext, Context, Entity, Global, Task};
use indexmap::IndexMap;

use crate::state::{self, AppState, Signal};

/// Streaming text changes the store many times a second. A lens follows at this pace.
const SETTLE: Duration = Duration::from_millis(400);

type Work<T> = Arc<dyn Fn(Case, Millis) -> T + Send + Sync>;

/// An answer about the open session, worked out again when the session or the playhead changes.
pub struct Study<T> {
    state: Entity<AppState>,
    work: Work<T>,
    pub answer: Option<Arc<T>>,
    /// A change arrived while the last run was still going.
    stale: bool,
    run: Option<Task<()>>,
    _subscription: gpui_kit::Subscription,
}

impl<T: Send + Sync + 'static> Study<T> {
    /// `work` gets the open session as it stood at the moment being looked at, and that moment.
    pub fn new(
        state: Entity<AppState>,
        cx: &mut App,
        work: impl Fn(Case, Millis) -> T + Send + Sync + 'static,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let subscription = cx.subscribe(&state, |this: &mut Self, _, signal, cx| match signal {
                Signal::Active => {
                    this.answer = None;
                    this.start(Duration::ZERO, cx);
                    cx.notify();
                }
                Signal::Playhead => this.start(Duration::from_millis(60), cx),
                Signal::Store(
                    Change::Sessions | Change::Session(_) | Change::Transcript(_) | Change::Message { .. },
                ) => this.start(SETTLE, cx),
                _ => {}
            });
            let mut this = Self {
                state,
                work: Arc::new(work),
                answer: None,
                stale: false,
                run: None,
                _subscription: subscription,
            };
            this.start(Duration::ZERO, cx);
            this
        })
    }

    /// Runs again after the lens changed something its work reads.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        self.start(Duration::ZERO, cx);
    }

    fn start(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if self.run.is_some() {
            self.stale = true;
            return;
        }
        self.run = Some(cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            loop {
                let Ok(input) = this.update(cx, |this, cx| {
                    this.stale = false;
                    let state = this.state.read(cx);
                    let case = state.active.as_ref().and_then(|id| Case::from_store(&state.store, id));
                    (case, state.playhead, this.work.clone())
                }) else {
                    return;
                };
                let (Some(case), playhead, work) = input else {
                    this.update(cx, |this, cx| {
                        (this.answer, this.run) = (None, None);
                        cx.notify();
                    })
                    .ok();
                    return;
                };
                let answer = cx
                    .background_executor()
                    .spawn(async move {
                        match playhead {
                            Some(moment) => work(case.at(moment), moment),
                            None => work(case, state::now()),
                        }
                    })
                    .await;
                let again = this.update(cx, |this, cx| {
                    this.answer = Some(Arc::new(answer));
                    cx.notify();
                    if !this.stale {
                        this.run = None;
                    }
                    this.stale
                });
                if !again.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(SETTLE).await;
            }
        }));
    }
}

/// Messages per request, and pages fetched per agent before giving up on the oldest ones.
const PAGE: u32 = 100;
const PAGES: usize = 8;
/// Agents read per session.
const AGENTS: usize = 40;

/// Past sessions with their messages, for lenses that look at more than the open one.
/// Every lens shares one, so a session is fetched once until it changes.
pub struct Archive {
    state: Entity<AppState>,
    /// Newest first.
    pub cases: IndexMap<Id, Arc<Case>>,
    /// Sessions asked for and not here yet.
    pub waiting: usize,
    pub failed: usize,
    run: Option<Task<()>>,
}

struct Shared(Entity<Archive>);

impl Global for Shared {}

impl Archive {
    pub fn shared(state: &Entity<AppState>, cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<Shared>() {
            return shared.0.clone();
        }
        let state = state.clone();
        let archive = cx.new(|_| Self { state, cases: IndexMap::new(), waiting: 0, failed: 0, run: None });
        cx.set_global(Shared(archive.clone()));
        archive
    }

    /// Fetches the `limit` most recently used sessions, or takes them from memory. Observe to follow.
    pub fn load(&mut self, limit: usize, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.demo.is_some() {
            return self.load_demo(cx);
        }
        let Some(api) = state.api.clone() else { return };
        let roots: Vec<SessionInfo> =
            state.store.roots().into_iter().take(limit).map(|session| session.info.clone()).collect();
        let known = |info: &SessionInfo| {
            let root = self.cases.get(&info.id)?.root()?;
            (root.info.time.updated >= info.time.updated).then_some(())
        };
        let wanted: Vec<SessionInfo> = roots.into_iter().filter(|info| known(info).is_none()).collect();
        if wanted.is_empty() {
            return;
        }
        (self.waiting, self.failed) = (wanted.len(), 0);
        cx.notify();
        self.run = Some(cx.spawn(async move |this, cx| {
            let mut answers =
                futures::stream::iter(wanted.into_iter().map(|info| fetch(api.clone(), info))).buffer_unordered(4);
            while let Some(answer) = answers.next().await {
                let alive = this.update(cx, |this, cx| {
                    this.waiting = this.waiting.saturating_sub(1);
                    match answer {
                        Some(case) => this.put(case),
                        None => this.failed += 1,
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
    }

    /// The demo has finished sessions on file. They join the store, so they can be opened too.
    fn load_demo(&mut self, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let cases = state.update(cx, |state, cx| {
            let past = sample::history(state::now());
            let fresh = past.iter().filter_map(Case::root).any(|root| state.store.session(&root.info.id).is_none());
            if fresh {
                for record in past.into_iter().flat_map(|case| case.records) {
                    let id = record.info.id.clone();
                    state.store.put_session(record.info);
                    state.store.set_messages(&id, record.messages, None);
                }
                cx.emit(Signal::Store(Change::Sessions));
            }
            let roots: Vec<Id> = state.store.roots().iter().map(|session| session.info.id.clone()).collect();
            roots.iter().filter_map(|id| Case::from_store(&state.store, id)).collect::<Vec<_>>()
        });
        cases.into_iter().for_each(|case| self.put(case));
        cx.notify();
    }

    fn put(&mut self, case: Case) {
        let Some(id) = case.root().map(|root| root.info.id.clone()) else { return };
        self.cases.insert(id, Arc::new(case));
        let updated = |case: &Case| case.root().map_or(0.0, |root| root.info.time.updated);
        self.cases.sort_by(|_, a, _, b| updated(b).total_cmp(&updated(a)));
    }

    /// A copy for a background thread. Cheap: the cases are shared.
    pub fn all(&self) -> Vec<Arc<Case>> {
        self.cases.values().cloned().collect()
    }
}

/// A session with its agents. None when the lead itself cannot be read.
async fn fetch(api: Api, root: SessionInfo) -> Option<Case> {
    let mut records = vec![read(&api, root).await?];
    let mut ix = 0;
    while ix < records.len() && records.len() < AGENTS {
        let parent = Some(Some(records[ix].info.id.to_string()));
        let query = SessionQuery { parent, limit: PAGE, ..Default::default() };
        if let Ok(page) = api.sessions(query).await {
            for info in page.items.into_iter().take(AGENTS - records.len()) {
                records.extend(read(&api, info).await);
            }
        }
        ix += 1;
    }
    Some(Case { records })
}

async fn read(api: &Api, info: SessionInfo) -> Option<Record> {
    let first = api.messages(&info.id, PAGE, None).await.ok()?;
    let (mut messages, mut older) = (first.items, first.older);
    for _ in 1..PAGES {
        let Some(cursor) = older.take() else { break };
        let Ok(page) = api.messages(&info.id, PAGE, Some(cursor.clone())).await else {
            older = Some(cursor);
            break;
        };
        older = page.older;
        messages.splice(0..0, page.items);
    }
    Some(Record { info, messages, partial: older.is_some() })
}
