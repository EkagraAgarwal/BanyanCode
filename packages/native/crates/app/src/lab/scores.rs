//! Model scoreboard: which model does best at which kind of task, from the user's own sessions.

mod paint;

use std::collections::{BTreeSet, HashSet, VecDeque};

use banyan_client::api::SessionQuery;
use banyan_client::lab::scores::board::{self, Board, Idea, Lens, Suggestion};
use banyan_client::lab::scores::{self, Book, Kind, VERSION, sample};
use banyan_client::{Api, Change, Id, Message, MessageBody, Millis, ModelRef, Part, SessionInfo, ToolKind};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Task, WeakEntity, Window};
use serde_json::json;

use super::{Badge, Feature, Lab, Running, Tone};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};

pub const FEATURE: Feature = Feature {
    id: "scores",
    name: "Model scoreboard",
    about: "Which model does best at which kind of task, learned from your own finished sessions.",
    icon: "trophy",
    key: "alt-m",
    start,
};

/// Sessions read back when the feature is switched on, newest first.
const HISTORY: usize = 60;
/// Sessions kept in the file. Older ones say little about today's models.
const KEPT: usize = 400;
const AT_ONCE: usize = 3;
/// The server's largest page of messages, and how many pages of one session are read.
const PAGE: u32 = 200;
const PAGES: usize = 6;

fn start(state: Entity<AppState>, _: WeakEntity<Lab>, window: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Scores::new(state, window, cx));
    let input = view.read(cx).task.focus_handle(cx);
    super::focus_with(FEATURE.id, input, cx);
    Running::new(view, |scores, _| Some(Badge { count: scores.fresh.len(), tone: Tone::Info }))
}

/// The board with everything the view shows of it worked out.
#[derive(Default)]
struct Shown {
    board: Board,
    ideas: Vec<Idea>,
    /// Per row and lens: the sentence, and the column of the best cell with whether that is certain.
    rows: Vec<[Said; 3]>,
}

#[derive(Clone, Default)]
struct Said {
    line: SharedString,
    best: Option<(usize, bool)>,
}

impl Shown {
    fn new(book: &Book, until: Option<Millis>) -> Self {
        let board = Board::new(book, until);
        let rows = board.rows.iter().map(|row| {
            Lens::ALL.map(|lens| Said {
                line: board.headline(row, lens).into(),
                best: board.leader(row, lens).map(|(cell, sure)| (cell.model, sure)),
            })
        });
        Self { rows: rows.collect(), ideas: board.ideas(), board }
    }
}

struct Scores {
    state: Entity<AppState>,
    demo: bool,
    book: Book,
    shown: Shown,
    lens: Lens,
    /// The cell whose sessions show, by kind and model id.
    open: Option<(Kind, String)>,
    task: Entity<InputState>,
    suggestion: Option<Suggestion>,
    /// Which of the ideas shows.
    idea: usize,
    /// Nothing is read or saved before the file is back.
    ready: bool,
    queue: VecDeque<Id>,
    reading: HashSet<Id>,
    /// Sessions read and asked for in this round, for the progress line.
    round: (usize, usize),
    failed: BTreeSet<Id>,
    skipped: HashSet<Id>,
    /// Verdicts on sessions that ended since the board was last looked at.
    fresh: HashSet<String>,
    since: Millis,
    working: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Scores {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task = cx.new(|cx| InputState::new(window, cx).placeholder("Describe a task to see which model suits it"));
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Sessions) => this.scan(None, cx),
                Signal::Store(Change::Session(id)) => this.scan(Some(id), cx),
                Signal::Playhead => this.rebuild(cx),
                _ => {}
            }),
            cx.subscribe(&task, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.suggest(cx);
                    cx.notify();
                }
            }),
        ];
        let lens = Settings::get(cx).lab_options.get(FEATURE.id).and_then(|options| options.get("lens"));
        let lens = lens.and_then(|lens| serde_json::from_value(lens.clone()).ok()).unwrap_or_default();
        let demo = state.read(cx).demo.is_some();
        let this = Self {
            state,
            demo,
            book: Book { version: VERSION, ..Default::default() },
            shown: Shown::default(),
            lens,
            open: None,
            task,
            suggestion: None,
            idea: 0,
            ready: false,
            queue: VecDeque::new(),
            reading: HashSet::new(),
            round: (0, 0),
            failed: BTreeSet::new(),
            skipped: HashSet::new(),
            fresh: HashSet::new(),
            since: now(),
            working: None,
            _subscriptions: subscriptions,
        };
        let stored = cx.background_executor().spawn(async move {
            let text = file(demo).and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
            Book::parse(&text)
        });
        cx.spawn(async move |this, cx| {
            let mut book = stored.await;
            this.update(cx, |this, cx| {
                if this.demo {
                    book.facts = sample::past(now()).into_iter().map(|facts| (facts.session.clone(), facts)).collect();
                }
                this.book = book;
                this.ready = true;
                this.rebuild(cx);
                this.scan(None, cx);
            })
            .ok();
        })
        .detach();
        this
    }

    /// Queues finished sessions that were not read yet, or ran again since. `only` limits it to one.
    fn scan(&mut self, only: Option<&Id>, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        let state = self.state.read(cx);
        let unread = |info: &SessionInfo| {
            !self.book.knows(info)
                && !self.reading.contains(&info.id)
                && !self.failed.contains(&info.id)
                && !self.skipped.contains(&info.id)
                && !self.queue.contains(&info.id)
        };
        let done = |id: &Id| {
            let session = state.store.session(id)?;
            (!session.run.is_live() && scores::finished(&session.info)).then_some(&session.info)
        };
        let mut found: Vec<&SessionInfo> = match only {
            Some(id) => done(id).into_iter().collect(),
            None => state.store.sessions.keys().filter_map(done).collect(),
        };
        found.sort_by(|a, b| scores::ended(b).total_cmp(&scores::ended(a)));
        let found: Vec<Id> =
            found.into_iter().take(HISTORY).filter(|info| unread(info)).map(|info| info.id.clone()).collect();
        if found.is_empty() {
            return;
        }
        if self.queue.is_empty() && self.reading.is_empty() {
            self.round = (0, 0);
        }
        self.round.1 += found.len();
        self.queue.extend(found);
        self.pump(cx);
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.reading.len() < AT_ONCE {
            let Some(id) = self.queue.pop_front() else { break };
            self.read(id, cx);
        }
        cx.notify();
    }

    fn read(&mut self, id: Id, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(info) = state.store.session(&id).map(|session| session.info.clone()) else {
            self.round.0 += 1;
            return;
        };
        let helpers: Vec<SessionInfo> = state.store.children(&id).iter().map(|child| child.info.clone()).collect();
        let whole = state.store.transcript(&id).filter(|known| known.loaded && known.older.is_none());
        let known = whole.map(|known| known.messages.clone());
        let api = state.api.clone();
        self.reading.insert(id.clone());
        cx.spawn(async move |this, cx| {
            let found = match (known, api) {
                (Some(messages), _) => Some((messages, helpers, false)),
                (None, Some(api)) => fetch(&api, &id, helpers).await,
                (None, None) => None,
            };
            let read = match found {
                Some((messages, helpers, partial)) => {
                    let read = async move { scores::read(&info, &messages, &helpers, partial) };
                    Ok(cx.background_executor().spawn(read).await)
                }
                None => Err(()),
            };
            this.update(cx, |this, cx| {
                this.reading.remove(&id);
                this.round.0 += 1;
                match read {
                    Ok(Some(facts)) => {
                        if facts.ended > this.since {
                            this.fresh.insert(facts.session.clone());
                        }
                        this.book.facts.insert(facts.session.clone(), facts);
                    }
                    // No model ever answered in it, so there is nothing to judge.
                    Ok(None) => {
                        this.skipped.insert(id);
                    }
                    Err(()) => {
                        this.failed.insert(id);
                    }
                }
                this.pump(cx);
                let settled = this.reading.is_empty();
                if settled || this.round.0.is_multiple_of(6) {
                    this.rebuild(cx);
                }
                if settled || this.round.0.is_multiple_of(20) {
                    this.save(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.failed.clear();
        self.scan(None, cx);
    }

    /// Works the board out off the UI thread. A newer call replaces one that is still running.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let (book, until) = (self.book.clone(), self.state.read(cx).playhead);
        let shown = cx.background_executor().spawn(async move { Shown::new(&book, until) });
        self.working = Some(cx.spawn(async move |this, cx| {
            let shown = shown.await;
            this.update(cx, |this, cx| {
                this.shown = shown;
                this.suggest(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.book.facts.sort_by(|_, a, _, b| b.ended.total_cmp(&a.ended));
        self.book.facts.truncate(KEPT);
        let mut book = self.book.clone();
        if self.demo {
            book.facts.clear();
        }
        let Some(path) = file(self.demo) else { return };
        cx.background_executor()
            .spawn(async move {
                let text = serde_json::to_string(&book).unwrap_or_default();
                // A half-written file would lose the corrections, so the old one stays until the new one is whole.
                let draft = path.with_extension("tmp");
                let saved = std::fs::write(&draft, text).and_then(|()| std::fs::rename(&draft, &path));
                if let Err(error) = saved {
                    tracing::warn!(%error, "the model scoreboard was not saved");
                }
            })
            .detach();
    }

    fn suggest(&mut self, cx: &mut Context<Self>) {
        let task = self.task.read(cx).value();
        let task = task.trim();
        self.suggestion = (!task.is_empty()).then(|| self.shown.board.suggest(task, self.lens));
    }

    fn look(&mut self, lens: Lens, cx: &mut Context<Self>) {
        self.lens = lens;
        Settings::change(cx, |settings| {
            settings.lab_options.insert(FEATURE.id.into(), json!({ "lens": lens }));
        });
        self.suggest(cx);
        cx.notify();
    }

    fn toggle(&mut self, kind: Kind, model: String, cx: &mut Context<Self>) {
        let next = Some((kind, model));
        self.open = if self.open == next { None } else { next };
        cx.notify();
    }

    /// Saying the same verdict twice takes it back.
    fn judge(&mut self, session: &str, good: bool, cx: &mut Context<Self>) {
        self.book.correct(session, |correction| {
            correction.good = if correction.good == Some(good) { None } else { Some(good) };
        });
        self.corrected(cx);
    }

    fn sort(&mut self, session: &str, kind: Kind, cx: &mut Context<Self>) {
        let read = self.book.facts.get(session).map(|facts| facts.kind);
        self.book.correct(session, |correction| correction.kind = (read != Some(kind)).then_some(kind));
        self.corrected(cx);
    }

    fn corrected(&mut self, cx: &mut Context<Self>) {
        self.save(cx);
        self.rebuild(cx);
    }

    /// The next new session starts with this model. Nothing is started here.
    fn choose(&mut self, model: ModelRef, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.notice(format!("Your next new session uses {}.", model.id), cx);
            state.new_model = Some(model);
            cx.notify();
        });
        cx.notify();
    }

    fn chosen(&self, model: &str, cx: &App) -> bool {
        self.state.read(cx).new_model.as_ref().is_some_and(|chosen| chosen.id == model)
    }

    fn seen(&mut self, cx: &mut Context<Self>) {
        if self.fresh.is_empty() {
            return;
        }
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                this.fresh.clear();
                this.since = now();
                cx.notify();
            })
            .ok();
        });
    }
}

fn file(demo: bool) -> Option<std::path::PathBuf> {
    super::file(if demo { "scores-demo" } else { FEATURE.id })
}

/// Loads a session's messages, oldest first, and its subagents when it has any.
async fn fetch(api: &Api, id: &Id, mut helpers: Vec<SessionInfo>) -> Option<(Vec<Message>, Vec<SessionInfo>, bool)> {
    let mut page = api.messages(id, PAGE, None).await.ok()?;
    let mut messages = page.items;
    for _ in 1..PAGES {
        let Some(cursor) = page.older.take() else { break };
        page = api.messages(id, PAGE, Some(cursor)).await.ok()?;
        messages.splice(0..0, std::mem::take(&mut page.items));
    }
    if helpers.is_empty() && messages.iter().any(delegates) {
        let query = SessionQuery { parent: Some(Some(id.to_string())), limit: 100, ..Default::default() };
        helpers = api.sessions(query).await.ok()?.items;
    }
    Some((messages, helpers, page.older.is_some()))
}

fn delegates(message: &Message) -> bool {
    let MessageBody::Assistant(assistant) = &message.body else { return false };
    assistant.content.iter().any(|part| matches!(part, Part::Tool(tool) if ToolKind::of(&tool.name) == ToolKind::Agent))
}
