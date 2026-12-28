//! Keeps the search index current with the store, off the UI thread, and reads other sessions into it on request.

use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use banyan_client::api::SessionQuery;
use banyan_client::index::{self, Card, Clock, Index, Text};
use banyan_client::{Api, ApiError, Change, Id, Message, Millis};
use gpui_kit::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Subscription, Task, WeakEntity};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::state::{AppState, Signal, now};
use crate::views::sessions::utc_offset;

/// Streaming text arrives in bursts. Waiting this long files a burst once.
const SETTLE: Duration = Duration::from_millis(250);
/// Text copied on the UI thread before it gets a turn again.
const BATCH: usize = 256 * 1024;
const PAGE: u32 = 200;
/// A breath between two requests, so reading everything never crowds out the user's own.
const PAUSE: Duration = Duration::from_millis(40);

/// The index holds something new.
pub struct Filed;

pub struct Library {
    state: Entity<AppState>,
    index: Arc<RwLock<Index>>,
    cards: FxHashMap<Id, Card>,
    /// Sessions the store does not know, found while reading the rest.
    extra: FxHashSet<Id>,
    /// What each filed message of the store looked like, and when it was written.
    filed: FxHashMap<Id, FxHashMap<Id, (u64, Millis)>>,
    /// Sessions read in full through the API. Their messages are in the index only.
    read: FxHashSet<Id>,
    latest: Millis,
    todo: Todo,
    pump: Option<Task<()>>,
    reading: Option<Reading>,
    _subscription: Subscription,
}

#[derive(Default)]
struct Todo {
    sessions: bool,
    messages: FxHashSet<(Id, Id)>,
    /// Transcripts to go through, each from a position on.
    transcripts: Vec<(Id, usize)>,
}

struct Reading {
    done: usize,
    missed: usize,
    tried: FxHashSet<Id>,
    _task: Task<()>,
}

enum Step {
    Card(Id, Card),
    Gone(Id),
    Put { session: Id, message: Id, created: Millis, texts: Vec<Text> },
    Remove(Id, Id),
}

/// How much of what exists can be found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Coverage {
    pub full: usize,
    pub part: usize,
    pub total: usize,
    pub missed: usize,
    pub reading: bool,
}

struct Shared(WeakEntity<Library>);

impl Global for Shared {}
impl EventEmitter<Filed> for Library {}

pub fn clock() -> Clock {
    Clock { now: now(), offset: utc_offset() }
}

impl Library {
    /// The one library, made for the first feature that needs it and gone with the last.
    pub fn shared(state: &Entity<AppState>, cx: &mut App) -> Entity<Self> {
        if let Some(known) = cx.try_global::<Shared>().and_then(|shared| shared.0.upgrade()) {
            return known;
        }
        let library = cx.new(|cx| Self::new(state.clone(), cx));
        cx.set_global(Shared(library.downgrade()));
        library
    }

    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&state, |this, _, signal, cx| {
            if let Signal::Store(change) = signal {
                this.note(change, cx);
            }
        });
        let transcripts = state.read(cx).store.transcripts.keys().map(|id| (id.clone(), 0)).collect();
        let mut this = Self {
            state,
            index: Arc::default(),
            cards: FxHashMap::default(),
            extra: FxHashSet::default(),
            filed: FxHashMap::default(),
            read: FxHashSet::default(),
            latest: 0.0,
            todo: Todo { sessions: true, transcripts, ..Todo::default() },
            pump: None,
            reading: None,
            _subscription: subscription,
        };
        this.wake(cx);
        this
    }

    pub fn index(&self) -> Arc<RwLock<Index>> {
        self.index.clone()
    }

    /// The newest moment in the store by the server's clock, which need not agree with this computer's.
    pub fn latest(&self) -> Millis {
        if self.latest > 0.0 { self.latest } else { now() }
    }

    fn note(&mut self, change: &Change, cx: &mut Context<Self>) {
        let session = match change {
            Change::Sessions | Change::Session(_) => {
                self.todo.sessions = true;
                return self.wake(cx);
            }
            Change::Message { session, .. } | Change::Transcript(session) => session,
            _ => return,
        };
        if self.state.read(cx).store.transcript(session).is_none() {
            // It went on without us, so what was read of it is no longer all of it.
            self.read.remove(session);
            return;
        }
        if let Change::Message { message, .. } = change {
            self.todo.messages.insert((session.clone(), message.clone()));
            return self.wake(cx);
        }
        self.todo.transcripts.retain(|(id, _)| id != session);
        self.todo.transcripts.push((session.clone(), 0));
        self.wake(cx);
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        if self.pump.is_some() {
            return;
        }
        self.pump = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let mut filed = false;
            loop {
                let taken = this.update(cx, |this, cx| {
                    let steps = this.take(cx);
                    if steps.is_empty() {
                        this.pump = None;
                        if filed {
                            cx.emit(Filed);
                        }
                    }
                    (steps, this.index())
                });
                let Ok((steps, index)) = taken else { return };
                if steps.is_empty() {
                    return;
                }
                filed = true;
                cx.background_executor().spawn(async move { file(&index, steps) }).await;
            }
        }));
    }

    /// The next few changes to file, copied out of the store.
    fn take(&mut self, cx: &App) -> Vec<Step> {
        let mut steps = Vec::new();
        let store = &self.state.read(cx).store;
        if std::mem::take(&mut self.todo.sessions) {
            for session in store.sessions.values() {
                let card = Card::of(&session.info);
                if self.cards.get(&session.info.id) != Some(&card) {
                    self.extra.remove(&session.info.id);
                    self.cards.insert(session.info.id.clone(), card.clone());
                    steps.push(Step::Card(session.info.id.clone(), card));
                }
            }
            let gone = |id: &Id, card: &Card| {
                let lost = card.parent.as_ref().is_some_and(|parent| !self.cards.contains_key(parent));
                !store.sessions.contains_key(id) && (!self.extra.contains(id) || lost)
            };
            let gone: Vec<Id> =
                self.cards.iter().filter(|(id, card)| gone(id, card)).map(|(id, _)| id.clone()).collect();
            for id in gone {
                self.cards.remove(&id);
                self.filed.remove(&id);
                self.read.remove(&id);
                steps.push(Step::Gone(id));
            }
        }
        let mut copied = 0;
        let mut put =
            |steps: &mut Vec<Step>, filed: &mut FxHashMap<Id, (u64, Millis)>, session: &Id, message: &Message| {
                let (stamp, created) = (index::stamp(message), message.time.created);
                if filed.insert(message.id.clone(), (stamp, created)).is_some_and(|known| known.0 == stamp) {
                    return 0;
                }
                let texts = index::read(message);
                self.latest = texts.iter().map(Text::at).fold(self.latest, Millis::max);
                let size = 64 + texts.iter().map(|text| text.label.len() + text.body.len()).sum::<usize>();
                steps.push(Step::Put { session: session.clone(), message: message.id.clone(), created, texts });
                size
            };
        for (session, message) in self.todo.messages.drain() {
            let Some(found) = store.transcript(&session).and_then(|known| known.get(&message)) else { continue };
            put(&mut steps, self.filed.entry(session.clone()).or_default(), &session, found);
        }
        while let Some((session, from)) = self.todo.transcripts.pop() {
            let Some(transcript) = store.transcript(&session) else { continue };
            let filed = self.filed.entry(session.clone()).or_default();
            for (ix, message) in transcript.messages.iter().enumerate().skip(from) {
                if copied > BATCH {
                    self.todo.transcripts.push((session, ix));
                    return steps;
                }
                copied += put(&mut steps, filed, &session, message);
            }
            if filed.len() <= transcript.messages.len() {
                continue;
            }
            // Messages before the first loaded one were only unloaded. The others were taken back.
            let first = transcript.messages.first().filter(|_| transcript.older.is_some());
            let first = first.map_or(Millis::NEG_INFINITY, |message| message.time.created);
            let gone: Vec<Id> = filed
                .iter()
                .filter(|(id, (_, created))| *created >= first && transcript.get(id).is_none())
                .map(|(id, _)| id.clone())
                .collect();
            for message in gone {
                filed.remove(&message);
                steps.push(Step::Remove(session.clone(), message));
            }
        }
        steps
    }

    fn is_full(&self, id: &Id, cx: &App) -> bool {
        let loaded = self.state.read(cx).store.transcript(id);
        self.read.contains(id) || loaded.is_some_and(|known| known.loaded && known.older.is_none())
    }

    pub fn coverage(&self, cx: &App) -> Coverage {
        let store = &self.state.read(cx).store;
        let full = self.cards.keys().filter(|id| self.is_full(id, cx)).count();
        let some = |id: &&Id| store.transcript(id).is_some_and(|known| !known.messages.is_empty());
        let part = self.cards.keys().filter(some).filter(|id| !self.is_full(id, cx)).count();
        Coverage {
            full,
            part,
            total: self.cards.len(),
            missed: self.reading.as_ref().map_or(0, |reading| reading.missed),
            reading: self.reading.is_some(),
        }
    }

    pub fn stop_reading(&mut self, cx: &mut Context<Self>) {
        self.reading = None;
        cx.notify();
    }

    /// Reads every session that is not loaded into the index, one request at a time. The store stays as it is.
    pub fn read_rest(&mut self, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            return;
        }
        let Some(api) = self.state.read(cx).api.clone() else {
            return self.state.update(cx, |state, cx| {
                state.notice("Could not read the other sessions: the service is not connected.", cx)
            });
        };
        let task = cx.spawn(async move |this, cx| {
            let ended = read_all(&this, &api, cx).await;
            this.update(cx, |this, cx| {
                let missed = this.reading.take().map_or(0, |reading| reading.missed);
                let trouble = match ended {
                    Err(error) => Some(format!("Stopped reading the other sessions: {error}")),
                    Ok(()) if missed > 0 => {
                        let what = if missed == 1 { "session" } else { "sessions" };
                        Some(format!("{missed} {what} could not be read. Press Read the rest to try again."))
                    }
                    Ok(()) => None,
                };
                if let Some(trouble) = trouble {
                    this.state.update(cx, |state, cx| state.notice(trouble, cx));
                }
                cx.emit(Filed);
                cx.notify();
            })
            .ok();
        });
        self.reading = Some(Reading { done: 0, missed: 0, tried: FxHashSet::default(), _task: task });
        cx.notify();
    }

    /// The most recently used session that still has unread messages, and the page to go on from.
    fn next_unread(&mut self, cx: &App) -> Option<(Id, Option<String>)> {
        let tried = &self.reading.as_ref()?.tried;
        let next = self
            .cards
            .iter()
            .filter(|(id, _)| !tried.contains(*id) && !self.is_full(id, cx))
            .max_by(|a, b| a.1.updated.total_cmp(&b.1.updated))
            .map(|(id, _)| id.clone())?;
        self.reading.as_mut()?.tried.insert(next.clone());
        let older = self.state.read(cx).store.transcript(&next).and_then(|known| known.older.clone());
        Some((next, older))
    }

    /// Adds sessions the store does not list.
    fn meet(&mut self, sessions: Vec<banyan_client::SessionInfo>) -> Vec<Step> {
        let mut steps = Vec::new();
        for info in sessions {
            if self.cards.contains_key(&info.id) {
                continue;
            }
            let card = Card::of(&info);
            self.extra.insert(info.id.clone());
            self.cards.insert(info.id.clone(), card.clone());
            steps.push(Step::Card(info.id, card));
        }
        steps
    }
}

async fn read_all(this: &WeakEntity<Library>, api: &Api, cx: &mut AsyncApp) -> Result<(), ApiError> {
    list(this, api, None, cx).await?;
    let mut failures = 0;
    while let Ok(Some((id, older))) = this.update(cx, |this, cx| this.next_unread(cx)) {
        let outcome = read_session(this, api, &id, older, cx).await;
        failures = if outcome.is_ok() { 0 } else { failures + 1 };
        let kept = this.update(cx, |this, cx| {
            if outcome.is_ok() {
                this.read.insert(id.clone());
            }
            if let Some(reading) = &mut this.reading {
                reading.done += 1;
                reading.missed += usize::from(outcome.is_err());
                // Often enough to see it move, seldom enough not to search again all the time.
                if reading.done % 5 == 0 {
                    cx.emit(Filed);
                }
            }
            cx.notify();
        });
        // One broken session is skipped. Three in a row mean the service is in trouble.
        if kept.is_err() || failures >= 3 {
            return outcome;
        }
    }
    Ok(())
}

/// Lists all top-level sessions, or the subagents of one.
async fn list(this: &WeakEntity<Library>, api: &Api, parent: Option<&Id>, cx: &mut AsyncApp) -> Result<(), ApiError> {
    let mut cursor = None;
    loop {
        let parent = Some(parent.map(|id| id.to_string()));
        let page = api.sessions(SessionQuery { parent, limit: PAGE, cursor, ..Default::default() }).await?;
        let Ok((steps, index)) = this.update(cx, |this, _| (this.meet(page.items), this.index())) else {
            return Ok(());
        };
        cx.background_executor().spawn(async move { file(&index, steps) }).await;
        cx.background_executor().timer(PAUSE).await;
        cursor = page.older;
        if cursor.is_none() {
            return Ok(());
        }
    }
}

async fn read_session(
    this: &WeakEntity<Library>,
    api: &Api,
    id: &Id,
    mut cursor: Option<String>,
    cx: &mut AsyncApp,
) -> Result<(), ApiError> {
    list(this, api, Some(id), cx).await?;
    loop {
        let page = api.messages(id, PAGE, cursor).await?;
        let Ok(index) = this.update(cx, |this, _| this.index()) else { return Ok(()) };
        let session = id.clone();
        let texts = async move {
            let put = |message: Message| Step::Put {
                session: session.clone(),
                created: message.time.created,
                texts: index::read(&message),
                message: message.id,
            };
            file(&index, page.items.into_iter().map(put).collect());
        };
        cx.background_executor().spawn(texts).await;
        cx.background_executor().timer(PAUSE).await;
        cursor = page.older;
        if cursor.is_none() {
            return Ok(());
        }
    }
}

fn file(index: &RwLock<Index>, steps: Vec<Step>) {
    let mut index = index.write().unwrap_or_else(PoisonError::into_inner);
    for step in steps {
        match step {
            Step::Card(id, card) => index.put_session(&id, card),
            Step::Gone(id) => index.remove_session(&id),
            Step::Put { session, message, created, texts } => index.put(&session, &message, created, texts),
            Step::Remove(session, message) => index.remove(&session, &message),
        }
    }
}
