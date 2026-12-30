//! The review desk: what changed, piece by piece, then checks, commit and push.

mod checks;
mod files;
mod git;
mod patch;
mod ready;
mod ship;
mod walk;
mod words;

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use banyan_client::Id;
use banyan_client::api::{DiffMode as VcsMode, Prompt};
use banyan_client::model::FileDiff;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffFile, DiffHunkSeparator, DiffLinePosition, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, FocusHandle, KeyBinding, SharedString, Subscription,
    UniformListScrollHandle, WeakEntity, Window, actions, canvas, div, px,
};

use crate::state::{AppState, Connection, PointedFile, Signal, Stage};
use crate::theme::Palette;
use crate::views::lapse;
use patch::{FilePatch, Hunk, Kind};

actions!(review, [NextHunk, PreviousHunk, Keep, Undo, Comment, CancelNote, NextFile, PreviousFile, Seen]);

/// Lines of context asked for, so folded regions can open without another request.
const FULL: u32 = 100_000;
/// Below this width of the diff pane, two columns are too thin to read.
const SPLIT_MIN: f32 = 720.0;
/// Below this width of the whole desk, the file list moves above the diff.
const STACK_BELOW: f32 = 620.0;
const LOW_BELOW: f32 = 420.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Session,
    Uncommitted,
    Branch,
}

impl Source {
    const ALL: [(Self, &'static str); 3] =
        [(Self::Session, "Last turn"), (Self::Uncommitted, "Not committed"), (Self::Branch, "This branch")];
}

#[derive(Clone, PartialEq)]
enum Load {
    Waiting,
    Loading,
    Ready,
    Failed(SharedString),
}

/// A piece the user took out of the working tree, kept so it can go back.
#[derive(Clone)]
struct Undone {
    id: u64,
    path: String,
    patch: String,
}

/// What the user decided about one session's changes. Kept in memory while the app runs.
#[derive(Default)]
struct Marks {
    /// Path to what it held when seen, so a file that changes afterwards counts as unseen.
    seen: HashMap<String, u64>,
    kept: HashSet<u64>,
    undone: HashMap<u64, Undone>,
    notes: Vec<Note>,
    checks: checks::Checks,
    message: SharedString,
}

/// Shelves the marks of the session being left and takes out those of the one being opened.
fn swap(shelved: &mut HashMap<Option<Id>, Marks>, marks: &mut Marks, previous: Option<Id>, next: Option<Id>) {
    let other = shelved.remove(&next).unwrap_or_default();
    shelved.insert(previous, std::mem::replace(marks, other));
}

/// Identifies the content of a file's changes.
fn stamp(file: &FilePatch) -> u64 {
    let mut hasher = DefaultHasher::new();
    file.text.hash(&mut hasher);
    hasher.finish()
}

fn rekey(undone: &mut HashMap<u64, Undone>, visible: &HashSet<u64>, working_tree: bool) {
    let changes: Vec<Undone> = undone.drain().map(|(_, change)| change).collect();
    for change in changes {
        let mut key = change.id;
        while undone.contains_key(&key) || (working_tree && visible.contains(&key)) {
            key = key.wrapping_add(1);
        }
        undone.insert(key, change);
    }
}

struct Note {
    path: String,
    side: DiffSide,
    line: usize,
    text: String,
}

pub struct Review {
    state: Entity<AppState>,
    source: Source,
    load: Load,
    /// The session the marks and notes below belong to.
    session: Option<Id>,
    /// Counts loads, so a slow answer for an earlier source is dropped.
    generation: u64,
    files: Arc<Vec<FilePatch>>,
    diff: Entity<DiffState>,
    /// Every piece as (file, hunk), in reading order.
    pieces: Vec<(usize, usize)>,
    current: usize,
    file: usize,
    marks: Marks,
    /// Marks of the sessions that are not open.
    shelved: HashMap<Option<Id>, Marks>,
    /// Pieces git is working on right now.
    busy: HashSet<u64>,
    errors: HashMap<u64, SharedString>,
    draft: Option<(String, DiffSide, usize)>,
    split: bool,
    tree: bool,
    narrow: bool,
    stacked: bool,
    /// Too low for a list above the changes. Every file has a header there anyway.
    low: bool,
    ship: ship::Ship,
    /// The ready header cell whose detail is open, if any.
    gate: Option<ready::Gate>,
    /// The code graph answer for `break_key`'s changed paths.
    break_state: ready::BreakState,
    break_key: Vec<String>,
    break_gen: u64,
    walk: Option<walk::Walk>,
    walk_line: walk::WalkLine,
    /// Changed path to the session that last edited it.
    authors: HashMap<String, Id>,
    /// Changed files more than one agent edited, with every editor.
    shared: Vec<ready::SharedFile>,
    /// Changed paths a running agent is editing now.
    running_edits: HashSet<String>,
    authors_key: Option<ready::AuthorsKey>,
    filter: Entity<InputState>,
    note_input: Entity<InputState>,
    list_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Review {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let context = Some("Review && !Input");
        cx.bind_keys([
            KeyBinding::new("escape", CancelNote, Some("Review")),
            KeyBinding::new("j", NextHunk, context),
            KeyBinding::new("k", PreviousHunk, context),
            KeyBinding::new("y", Keep, context),
            KeyBinding::new("u", Undo, context),
            KeyBinding::new("c", Comment, context),
            KeyBinding::new("n", NextFile, context),
            KeyBinding::new("p", PreviousFile, context),
            KeyBinding::new("v", Seen, context),
        ]);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files"));
        let note_input = cx.new(|cx| InputState::new(window, cx).placeholder("What should change here?"));
        let ship = ship::Ship::new(window, cx);
        let diff = cx.new(|cx| DiffState::new(Vec::new(), cx));
        let subscriptions = vec![
            cx.subscribe_in(&filter, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&note_input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_note(window, cx);
                }
            }),
            cx.subscribe_in(&state, window, |this, _, signal, window, cx| this.on_signal(signal, window, cx)),
        ];
        let session = state.read(cx).active.clone();
        Self {
            state,
            source: Source::Session,
            load: Load::Waiting,
            session,
            generation: 0,
            files: Arc::default(),
            diff,
            pieces: Vec::new(),
            current: 0,
            file: 0,
            marks: Marks::default(),
            shelved: HashMap::new(),
            busy: HashSet::new(),
            errors: HashMap::new(),
            draft: None,
            split: false,
            tree: false,
            narrow: false,
            stacked: false,
            low: false,
            ship,
            gate: None,
            break_state: ready::BreakState::Idle,
            break_key: Vec::new(),
            break_gen: 0,
            walk: None,
            walk_line: walk::WalkLine::default(),
            authors: HashMap::new(),
            shared: Vec::new(),
            running_edits: HashSet::new(),
            authors_key: None,
            filter,
            note_input,
            list_scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn visible(&self, cx: &App) -> bool {
        self.state.read(cx).stage == Stage::Review
    }

    fn on_signal(&mut self, signal: &Signal, window: &mut Window, cx: &mut Context<Self>) {
        match signal {
            Signal::Stage if self.visible(cx) => {
                self.focus.focus(window, cx);
                // The working tree may have moved on since the last visit. A demo never does.
                if self.load != Load::Ready || self.state.read(cx).demo.is_none() {
                    self.reload(cx);
                }
            }
            Signal::Active | Signal::Connection => {
                let active = self.state.read(cx).active.clone();
                // Picking another agent of the same session also reports Active.
                if matches!(signal, Signal::Active) && self.session == active {
                    return;
                }
                if matches!(signal, Signal::Active) {
                    self.switch_session(active, window, cx);
                }
                self.load = Load::Waiting;
                if self.visible(cx) {
                    self.reload(cx);
                }
            }
            _ => {}
        }
    }

    /// Puts this session's marks away and brings back the other's.
    fn switch_session(&mut self, next: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.marks.message = self.ship.message.read(cx).value();
        self.marks.checks.forget_running();
        let previous = std::mem::replace(&mut self.session, next.clone());
        swap(&mut self.shelved, &mut self.marks, previous, next);
        let message = self.marks.message.clone();
        self.ship.message.update(cx, |input, cx| input.set_value(message, window, cx));
        self.ship.output = None;
        self.errors.clear();
        self.walk = None;
        self.walk_line.reset();
        // The other session's files must not show under these marks while its own load.
        self.files = Arc::default();
        self.pieces.clear();
    }

    fn marks_of(&mut self, session: &Option<Id>) -> &mut Marks {
        if self.session == *session { &mut self.marks } else { self.shelved.entry(session.clone()).or_default() }
    }

    /// A comment still being typed becomes a comment, so leaving it does not lose the words.
    fn keep_draft(&mut self, cx: &App) {
        let text = self.note_input.read(cx).value().trim().to_owned();
        if let Some((path, side, line)) = self.draft.take()
            && !text.is_empty()
        {
            self.marks.notes.push(Note { path, side, line, text });
        }
    }

    fn is_seen(&self, file: &FilePatch) -> bool {
        self.marks.seen.get(&file.path) == Some(&stamp(file))
    }

    fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.source != source {
            self.source = source;
            self.walk = None;
            self.walk_line.reset();
            self.files = Arc::default();
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let state = self.state.read(cx);
        type Request = std::pin::Pin<Box<dyn Future<Output = Result<Vec<FileDiff>, String>>>>;
        let request: Request = if let Some(seed) = &state.demo {
            if self.source != Source::Session {
                return self.fail("The demo has no git repository. Switch to Last turn.", cx);
            }
            let diffs = seed.diffs.clone();
            Box::pin(async move { Ok(diffs) })
        } else {
            let Some(api) = &state.api else {
                let why = match &state.connection {
                    Connection::Failed(why) => why.clone(),
                    _ => "Waiting for the BanyanCode service.".into(),
                };
                return self.fail(why, cx);
            };
            match self.source {
                Source::Session => {
                    let Some(id) = &state.active else {
                        return self.fail("Open a session to see what it changed.", cx);
                    };
                    let answer = api.session_diff(id, None, None, Some(FULL));
                    Box::pin(async move { answer.await.map_err(|error| error.to_string()) })
                }
                Source::Uncommitted | Source::Branch => {
                    let mode = if self.source == Source::Branch { VcsMode::Branch } else { VcsMode::Working };
                    let answer = api.vcs_diff(&state.directory, mode, Some(FULL));
                    Box::pin(async move { answer.await.map_err(|error| error.to_string()) })
                }
            }
        };
        self.load = Load::Loading;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            let parsed = match answer {
                Ok(diffs) => Ok(cx.background_executor().spawn(async move { prepare(diffs) }).await),
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match parsed {
                    Ok((files, shown)) => this.install(files, shown, cx),
                    Err(error) => this.fail(format!("Could not load the changes: {error}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn fail(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.load = Load::Failed(text.into());
        self.walk = None;
        self.walk_line.reset();
        self.files = Arc::default();
        self.pieces.clear();
        cx.notify();
    }

    fn install(&mut self, files: Vec<FilePatch>, shown: Vec<DiffFile>, cx: &mut Context<Self>) {
        self.load = Load::Ready;
        let visible = files.iter().flat_map(|file| file.hunks.iter().map(|hunk| hunk.id)).collect();
        rekey(&mut self.marks.undone, &visible, self.source != Source::Session);
        cx.notify();
        // An unchanged answer must not throw away scrolling and opened folds.
        if *self.files == files {
            return;
        }
        self.pieces = files
            .iter()
            .enumerate()
            .flat_map(|(file, patch)| (0..patch.hunks.len()).map(move |hunk| (file, hunk)))
            .collect();
        self.files = Arc::new(files);
        self.current = 0;
        self.file = 0;
        self.refresh_walk();
        self.errors.clear();
        self.keep_draft(cx);
        self.diff.update(cx, |diff, cx| diff.set_files(shown, cx));
    }

    fn piece(&self, ix: usize) -> Option<(&FilePatch, &Hunk)> {
        let &(file, hunk) = self.pieces.get(ix)?;
        let file = self.files.get(file)?;
        Some((file, file.hunks.get(hunk)?))
    }

    /// Makes a piece the current one and brings it into view.
    fn go(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((file, hunk)) = self.piece(ix) else { return };
        let position = match (hunk.lead(), hunk.first_change()) {
            (Some(line), _) => Some(DiffLinePosition::new(file.path.clone(), DiffSide::Modified, line as usize)),
            _ => None,
        };
        let path = file.path.clone();
        self.current = ix;
        self.file = self.pieces[ix].0;
        self.sync_walk(self.file);
        self.diff.update(cx, |diff, cx| match position {
            Some(position) => diff.scroll_to_line(position, cx),
            None => diff.scroll_to_file(&path, cx),
        });
        cx.notify();
    }

    fn open_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(ix) else { return };
        let path = file.path.clone();
        // Opening a file in the diff pane is seeing it.
        self.marks.seen.insert(path.clone(), stamp(file));
        self.file = ix;
        self.sync_walk(ix);
        if let Some(piece) = self.pieces.iter().position(|piece| piece.0 == ix) {
            self.current = piece;
        }
        self.diff.update(cx, |diff, cx| diff.scroll_to_file(&path, cx));
        cx.notify();
    }

    fn step_file(&mut self, by: isize, cx: &mut Context<Self>) {
        let order = self.filtered(cx);
        let Some(last) = order.len().checked_sub(1) else { return };
        let at = order.iter().position(|&ix| ix == self.file);
        let next = at.map_or(0, |at| at.saturating_add_signed(by).min(last));
        self.open_file(order[next], cx);
    }

    fn toggle_seen(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(ix) else { return };
        if self.is_seen(file) {
            self.marks.seen.remove(&file.path);
        } else {
            self.marks.seen.insert(file.path.clone(), stamp(file));
        }
        cx.notify();
    }

    fn keep(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(id) = self.piece(ix).map(|(_, hunk)| hunk.id) else { return };
        if self.marks.undone.contains_key(&id) {
            return;
        }
        if !self.marks.kept.remove(&id) {
            self.marks.kept.insert(id);
        }
        self.current = ix;
        cx.notify();
    }

    /// Takes a piece out of the working tree, or puts an undone one back.
    fn undo(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((file, hunk)) = self.piece(ix) else { return };
        let id = hunk.id;
        let restore = self.marks.undone.contains_key(&id);
        let undone = |id| self.marks.undone.contains_key(&id);
        let change = Undone { id, path: file.path.clone(), patch: patch::hunk_patch(file, hunk, undone) };
        self.current = ix;
        self.turn(id, change, restore, cx);
    }

    fn turn(&mut self, id: u64, change: Undone, restore: bool, cx: &mut Context<Self>) {
        self.errors.remove(&id);
        self.marks.kept.remove(&id);
        let state = self.state.read(cx);
        // The demo's files do not exist, so it only marks the piece.
        if state.demo.is_some() {
            if restore {
                self.marks.undone.remove(&id);
            } else {
                self.marks.undone.insert(id, change);
            }
            return cx.notify();
        }
        if !self.busy.insert(id) {
            return;
        }
        let dir = state.directory.clone();
        let session = self.session.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = change.clone();
            let done =
                cx.background_executor().spawn(async move { git::apply(&dir, &job.path, &job.patch, !restore) }).await;
            this.update(cx, |this, cx| {
                this.busy.remove(&id);
                match done {
                    Ok(()) if restore => {
                        this.marks_of(&session).undone.remove(&id);
                    }
                    Ok(()) => {
                        this.marks_of(&session).undone.insert(id, change);
                    }
                    Err(error) => {
                        let what = if restore { "put back" } else { "undo" };
                        let text = format!("Could not {what} this piece: {error}");
                        this.state.update(cx, |state, cx| state.notice(text.clone(), cx));
                        this.errors.insert(id, text.into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_note(&mut self, path: String, side: DiffSide, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.draft = Some((path, side, line));
        self.note_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn ask(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((file, line)) = self.piece(ix).and_then(|(file, hunk)| Some((file, hunk.first_change()?))) else {
            return;
        };
        let (side, number) = match line.kind {
            Kind::Delete => (DiffSide::Original, line.old),
            _ => (DiffSide::Modified, line.new),
        };
        let path = file.path.clone();
        self.current = ix;
        self.start_note(path, side, number.unwrap_or(1) as usize, window, cx);
    }

    fn cancel_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        if self.walk.is_some() {
            self.end_walk(cx);
        }
    }

    fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn send_notes(&mut self, cx: &mut Context<Self>) {
        if self.marks.notes.is_empty() {
            return;
        }
        let list: String = self
            .marks
            .notes
            .iter()
            .map(|note| {
                let old = if note.side == DiffSide::Original { " (removed line)" } else { "" };
                format!("\n- {}:{}{old}: {}", note.path, note.line, note.text)
            })
            .collect();
        let prompt = Prompt { text: format!("Please make these changes:{list}"), ..Default::default() };
        cx.notify();
        let state = self.state.read(cx);
        let (api, demo) = (state.api.as_ref(), state.demo.is_some());
        let request = match (api, state.shown()) {
            (None, _) if !demo => return self.keep_notes("the service is not connected", cx),
            (Some(api), Some(id)) if !demo => api.prompt(id, prompt),
            _ => {
                self.marks.notes.clear();
                return self.state.update(cx, |state, cx| {
                    state.send(prompt, cx);
                });
            }
        };
        let (session, notes) = (self.session.clone(), std::mem::take(&mut self.marks.notes));
        self.state.update(cx, |state, cx| state.seek(None, cx));
        cx.spawn(async move |this, cx| {
            let Err(error) = request.await else { return };
            this.update(cx, |this, cx| {
                this.marks_of(&session).notes.splice(0..0, notes);
                this.keep_notes(&error.to_string(), cx);
            })
            .ok();
        })
        .detach();
    }

    fn keep_notes(&mut self, why: &str, cx: &mut Context<Self>) {
        let text = format!("Could not send the comments, so they are still here: {why}.");
        self.state.update(cx, |state, cx| state.notice(text, cx));
        cx.notify();
    }

    fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let sources = Source::ALL.map(|(source, label)| {
            Button::new(label)
                .ghost()
                .xsmall()
                .label(label)
                .selected(self.source == source)
                .on_click(cx.listener(move |this, _, _, cx| this.set_source(source, cx)))
        });
        let split = self.split && !self.narrow;
        let view = [(false, "Unified"), (true, "Side by side")].map(|(value, label)| {
            Button::new(label)
                .ghost()
                .xsmall()
                .label(label)
                .selected(split == value)
                .when(value && self.narrow, |button| button.tooltip("Too narrow for two columns"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.split = value;
                    cx.notify();
                }))
        });
        let group = || h_flex().gap_1();
        h_flex()
            .flex_none()
            .min_h(px(40.))
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(p.line)
            .child(group().children(sources))
            .child(group().children(view))
            .child(
                Button::new("review-refresh")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Redo2)
                    .tooltip("Load the changes again")
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
            .when(!self.files.is_empty(), |bar| {
                bar.child(div().flex_1()).child(
                    Button::new("time-lapse")
                        .ghost()
                        .xsmall()
                        .label("Time-lapse")
                        .tooltip("Watch how agents wrote the open file")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let Some(path) = this.files.get(this.file).map(|file| file.path.clone()) else { return };
                            let folder = this.state.read(cx).directory.clone();
                            let file = PointedFile { folder, path, lines: None };
                            lapse::open(&this.state, &file, window, cx);
                        })),
                )
            })
            .when(self.files.len() >= 2, |bar| {
                bar.child(
                    Button::new("walk-through")
                        .ghost()
                        .xsmall()
                        .label("Walk through")
                        .selected(self.walk.is_some())
                        .tooltip("Go through the files in an order that is easy to follow")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_walk(cx))),
                )
            })
    }

    /// What hangs under the diff's lines: action bars and notes.
    fn annotated(&self) -> (Vec<DiffAnnotation>, HashMap<ElementId, Card>) {
        let mut annotations = Vec::new();
        let mut cards = HashMap::new();
        let split = self.split && !self.narrow;
        let mut add = |annotation: DiffAnnotation, card| {
            cards.insert(annotation.id().clone(), card);
            annotations.push(if split { annotation.full_width() } else { annotation });
        };
        let mut number = (usize::MAX, 0);
        for (ix, &(file_ix, _)) in self.pieces.iter().enumerate() {
            let Some((file, hunk)) = self.piece(ix) else { continue };
            number = if number.0 == file_ix { (file_ix, number.1 + 1) } else { (file_ix, 1) };
            let id: ElementId = ("piece", ix).into();
            let annotation = match hunk.lead() {
                Some(line) => DiffAnnotation::line(
                    id,
                    DiffLinePosition::new(file.path.clone(), DiffSide::Modified, line as usize),
                ),
                None => DiffAnnotation::file(id, file.path.clone()),
            };
            add(
                annotation,
                Card::Piece {
                    ix,
                    label: format!("Change {} of {}", number.1, file.hunks.len()).into(),
                    added: hunk.count(Kind::Add),
                    removed: hunk.count(Kind::Delete),
                    kept: self.marks.kept.contains(&hunk.id),
                    undone: self.marks.undone.contains_key(&hunk.id),
                    busy: self.busy.contains(&hunk.id),
                    current: ix == self.current,
                    error: self.errors.get(&hunk.id).cloned(),
                },
            );
        }
        let mut lines: Vec<(&str, DiffSide, usize)> = self
            .marks
            .notes
            .iter()
            .map(|note| (note.path.as_str(), note.side, note.line))
            .chain(self.draft.iter().map(|draft| (draft.0.as_str(), draft.1, draft.2)))
            .collect();
        let mut done = HashSet::new();
        lines.retain(|&(path, side, line)| done.insert((path, side == DiffSide::Original, line)));
        for (path, side, line) in lines {
            let here = |other: (&str, DiffSide, usize)| other == (path, side, line);
            let id: ElementId = SharedString::from(format!("note-{path}-{}-{line}", side == DiffSide::Original)).into();
            add(
                DiffAnnotation::line(id, DiffLinePosition::new(path.to_owned(), side, line)),
                Card::Notes {
                    notes: self
                        .marks
                        .notes
                        .iter()
                        .enumerate()
                        .filter(|(_, note)| here((&note.path, note.side, note.line)))
                        .map(|(ix, note)| (ix, note.text.clone().into()))
                        .collect(),
                    draft: self.draft.as_ref().is_some_and(|d| here((&d.0, d.1, d.2))),
                },
            );
        }
        (annotations, cards)
    }

    fn diff_pane(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mode = if self.split && !self.narrow { DiffMode::Split } else { DiffMode::Unified };
        if self.diff.read(cx).mode() != mode {
            self.diff.update(cx, |diff, cx| diff.set_mode(mode, cx));
        }
        let (annotations, cards) = self.annotated();
        let review = cx.weak_entity();
        let note_input = self.note_input.clone();
        let adder = review.clone();
        let measure = cx.weak_entity();
        let narrow = self.narrow;
        v_flex()
            .relative()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = f32::from(bounds.size.width) < SPLIT_MIN;
                        if next != narrow {
                            let measure = measure.clone();
                            cx.defer(move |cx| {
                                measure
                                    .update(cx, |this, cx| {
                                        this.narrow = next;
                                        cx.notify();
                                    })
                                    .ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Diff::new(&self.diff)
                        .size_full()
                        .hunk_separator(DiffHunkSeparator::None)
                        .annotations(annotations)
                        .render_annotation(move |annotation, _, _| match cards.get(annotation.id()) {
                            Some(card) => card.draw(p, &review, &note_input),
                            None => div().into_any_element(),
                        })
                        .on_add_annotation(move |range, window, cx| {
                            let (path, side, line) = (range.path().to_string(), range.end_side(), range.end());
                            adder.update(cx, |this, cx| this.start_note(path, side, line, window, cx)).ok();
                        }),
                ),
            )
            .into_any_element()
    }

    fn message(&self, p: Palette, title: &str, detail: SharedString) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_1()
            .p_4()
            .child(div().text_color(p.text).child(title.to_owned()))
            .child(div().text_sm().text_center().text_color(p.muted).child(detail))
            .into_any_element()
    }

    fn notes_bar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.marks.notes.len();
        let first = self.marks.notes.first().map(|note| format!("{}:{} {}", note.path, note.line, note.text));
        h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .py_1()
            .border_t_1()
            .border_color(p.line)
            .bg(p.raised)
            .text_sm()
            .child(div().flex_none().child(if count == 1 {
                "1 comment".to_owned()
            } else {
                format!("{count} comments")
            }))
            .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(first.unwrap_or_default()))
            .child(Button::new("clear-notes").ghost().xsmall().label("Discard").on_click(cx.listener(
                |this, _, _, cx| {
                    this.marks.notes.clear();
                    cx.notify();
                },
            )))
            .child(
                Button::new("send-notes")
                    .primary()
                    .xsmall()
                    .label("Send to agent")
                    .on_click(cx.listener(|this, _, _, cx| this.send_notes(cx))),
            )
    }

    /// Undone pieces that a reload no longer shows, so they can still go back.
    fn gone_bar(&self, gone: Vec<(u64, Undone)>, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().flex_none().max_h(px(72.)).id("gone").overflow_y_scroll().border_t_1().border_color(p.line).children(
            gone.into_iter().enumerate().map(|(ix, (id, change))| {
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.muted)
                            .child(format!("Undone in {}", change.path)),
                    )
                    .child(
                        Button::new(("restore", ix))
                            .ghost()
                            .xsmall()
                            .label("Put back")
                            .on_click(cx.listener(move |this, _, _, cx| this.turn(id, change.clone(), true, cx))),
                    )
            }),
        )
    }
}

/// Parses on the background executor: the patches, and the viewer's own form of them.
fn prepare(diffs: Vec<FileDiff>) -> (Vec<FilePatch>, Vec<DiffFile>) {
    let mut files: Vec<FilePatch> = diffs
        .iter()
        .map(|diff| {
            let mut file = patch::parse(&diff.file, &diff.status, &diff.patch);
            if file.hunks.is_empty() {
                (file.additions, file.deletions) = (diff.additions, diff.deletions);
            }
            file
        })
        .collect();
    // Same order as the tree, so n and p walk the list top to bottom.
    files.sort_by(|a, b| files::order(&a.path, &b.path));
    let shown = files
        .iter()
        .flat_map(|file| {
            DiffFile::parse(&file.text).unwrap_or_else(|error| {
                tracing::warn!(%error, path = file.path, "a patch could not be shown");
                Vec::new()
            })
        })
        .collect();
    (files, shown)
}

enum Card {
    Piece {
        ix: usize,
        label: SharedString,
        added: usize,
        removed: usize,
        kept: bool,
        undone: bool,
        busy: bool,
        current: bool,
        error: Option<SharedString>,
    },
    Notes {
        notes: Vec<(usize, SharedString)>,
        draft: bool,
    },
}

/// A button handler that reaches back into the desk from inside the diff viewer.
fn on(
    review: &WeakEntity<Review>,
    act: impl Fn(&mut Review, &mut Window, &mut Context<Review>) + 'static,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    let review = review.clone();
    move |_, window, cx| {
        review.update(cx, |this, cx| act(this, window, cx)).ok();
    }
}

impl Card {
    fn draw(&self, p: Palette, review: &WeakEntity<Review>, input: &Entity<InputState>) -> AnyElement {
        match self {
            Self::Piece { ix, label, added, removed, kept, undone, busy, current, error } => {
                let ix = *ix;
                let state = if *busy {
                    Some(("Working", p.amber))
                } else if *undone {
                    Some(("Undone", p.coral))
                } else {
                    kept.then_some(("Kept", p.leaf))
                };
                v_flex()
                    .w_full()
                    .px_2()
                    .py_1()
                    .font_family(".SystemUIFont")
                    .bg(p.raised)
                    .border_y_1()
                    .border_l_2()
                    .border_color(if *current { p.lime } else { p.line })
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .text_xs()
                            .child(div().text_color(p.muted).child(label.clone()))
                            .child(div().text_color(p.leaf).child(format!("+{added}")))
                            .child(div().text_color(p.coral).child(format!("−{removed}")))
                            .when_some(state, |row, (text, color)| row.child(div().text_color(color).child(text)))
                            .child(div().flex_1())
                            .when(!*undone, |row| {
                                row.child(
                                    Button::new(("keep", ix))
                                        .ghost()
                                        .xsmall()
                                        .label("Keep")
                                        .selected(*kept)
                                        .tooltip("Mark as reviewed (y)")
                                        .on_click(on(review, move |this, _, cx| this.keep(ix, cx))),
                                )
                            })
                            .child(
                                Button::new(("undo", ix))
                                    .ghost()
                                    .xsmall()
                                    .label(if *undone { "Put back" } else { "Undo" })
                                    .tooltip(if *undone {
                                        "Apply this piece again (u)"
                                    } else {
                                        "Take this piece out of the file (u)"
                                    })
                                    .on_click(on(review, move |this, _, cx| this.undo(ix, cx))),
                            )
                            .child(
                                Button::new(("ask", ix))
                                    .ghost()
                                    .xsmall()
                                    .label("Ask for a change")
                                    .tooltip("Comment on this piece (c)")
                                    .on_click(on(review, move |this, window, cx| this.ask(ix, window, cx))),
                            ),
                    )
                    .when_some(error.clone(), |card, error| {
                        card.child(div().text_xs().text_color(p.coral).child(error))
                    })
                    .into_any_element()
            }
            Self::Notes { notes, draft } => v_flex()
                .w_full()
                .gap_1()
                .px_2()
                .py_1()
                .font_family(".SystemUIFont")
                .bg(p.lifted)
                .border_l_2()
                .border_color(p.amber)
                .children(notes.iter().map(|(ix, text)| {
                    let ix = *ix;
                    h_flex().gap_2().text_sm().child(div().flex_1().min_w_0().child(text.clone())).child(
                        Button::new(("drop-note", ix)).ghost().xsmall().label("Remove").on_click(on(
                            review,
                            move |this, _, cx| {
                                if ix < this.marks.notes.len() {
                                    this.marks.notes.remove(ix);
                                    cx.notify();
                                }
                            },
                        )),
                    )
                }))
                .when(*draft, |card| {
                    card.child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(input).small()))
                            .child(
                                Button::new("save-note")
                                    .primary()
                                    .xsmall()
                                    .label("Add comment")
                                    .on_click(on(review, |this, window, cx| this.save_note(window, cx))),
                            )
                            .child(
                                Button::new("cancel-note")
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(on(review, |this, window, cx| this.cancel_note(window, cx))),
                            ),
                    )
                })
                .into_any_element(),
        }
    }
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let body = match self.load.clone() {
            Load::Failed(why) => self.message(p, "Nothing to review", why),
            Load::Waiting | Load::Loading if self.files.is_empty() => {
                self.message(p, "Loading changes", "Reading what changed.".into())
            }
            _ if self.files.is_empty() => self.message(
                p,
                "Nothing changed",
                match self.source {
                    Source::Session => "The last turn did not edit any files.",
                    Source::Uncommitted => "Everything is committed.",
                    Source::Branch => "This branch matches the default branch.",
                }
                .into(),
            ),
            _ => {
                let list = self.file_pane(p, cx);
                let diff = self.diff_pane(p, cx);
                if self.stacked {
                    v_flex()
                        .size_full()
                        .when(!self.low, |pane| {
                            pane.child(div().h(px(108.)).flex_none().border_b_1().border_color(p.line).child(list))
                        })
                        .child(div().flex_1().min_h_0().child(diff))
                        .into_any_element()
                } else {
                    h_flex()
                        .size_full()
                        .items_stretch()
                        .child(div().w(px(230.)).flex_none().border_r_1().border_color(p.line).child(list))
                        .child(div().flex_1().min_w_0().child(diff))
                        .into_any_element()
                }
            }
        };
        let visible: HashSet<u64> = self.files.iter().flat_map(|file| file.hunks.iter().map(|hunk| hunk.id)).collect();
        let gone: Vec<(u64, Undone)> = self
            .marks
            .undone
            .iter()
            .filter(|(id, _)| !visible.contains(id))
            .map(|(id, change)| (*id, change.clone()))
            .collect();
        let measure = cx.weak_entity();
        let shape = (self.stacked, self.low);
        v_flex()
            .id("review")
            .key_context("Review")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .on_action(cx.listener(|this, _: &NextHunk, _, cx| {
                this.go((this.current + 1).min(this.pieces.len().saturating_sub(1)), cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousHunk, _, cx| this.go(this.current.saturating_sub(1), cx)))
            .on_action(cx.listener(|this, _: &Keep, _, cx| this.keep(this.current, cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(this.current, cx)))
            .on_action(cx.listener(|this, _: &Comment, window, cx| this.ask(this.current, window, cx)))
            .on_action(cx.listener(|this, _: &CancelNote, window, cx| this.cancel_note(window, cx)))
            .on_action(cx.listener(|this, _: &NextFile, _, cx| this.step_file(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousFile, _, cx| this.step_file(-1, cx)))
            .on_action(cx.listener(|this, _: &Seen, _, cx| this.toggle_seen(this.file, cx)))
            .on_key_down(cx.listener(Self::walk_key))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next =
                            (f32::from(bounds.size.width) < STACK_BELOW, f32::from(bounds.size.height) < LOW_BELOW);
                        if next != shape {
                            let measure = measure.clone();
                            cx.defer(move |cx| {
                                measure
                                    .update(cx, |this, cx| {
                                        (this.stacked, this.low) = next;
                                        cx.notify();
                                    })
                                    .ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(self.ready_header(p, cx))
            .child(self.toolbar(p, cx))
            .when(self.walk.is_some(), |desk| desk.child(self.walk_bar(p, cx)))
            .child(div().flex_1().min_h_0().child(body))
            .when(!gone.is_empty(), |desk| desk.child(self.gone_bar(gone, p, cx)))
            .when(!self.marks.notes.is_empty(), |desk| desk.child(self.notes_bar(p, cx)))
            .when(!self.files.is_empty(), |desk| desk.child(self.ship_bar(p, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_equal_piece_does_not_look_undone() {
        let piece = |id| Undone { id, path: "a.txt".into(), patch: format!("{id}") };
        let mut undone = HashMap::from([(7, piece(7)), (9, piece(9))]);
        rekey(&mut undone, &HashSet::from([7, 8]), true);
        assert!(!undone.contains_key(&7) && !undone.contains_key(&8));
        assert_eq!(undone.len(), 2);
        rekey(&mut undone, &HashSet::from([7, 8, 9]), false);
        assert!(undone.contains_key(&7) && undone.contains_key(&9));
        undone.insert(10, piece(7));
        rekey(&mut undone, &HashSet::from([7]), true);
        assert_eq!(undone.len(), 3);
    }

    #[test]
    fn marks_come_back_with_their_session() {
        let (first, second) = (Some(Id::from("a")), Some(Id::from("b")));
        let mut shelved = HashMap::new();
        let mut marks = Marks::default();
        marks.kept.insert(7);
        marks.notes.push(Note { path: "a.rs".into(), side: DiffSide::Modified, line: 3, text: "why".into() });
        swap(&mut shelved, &mut marks, first.clone(), second.clone());
        assert!(marks.kept.is_empty() && marks.notes.is_empty());
        swap(&mut shelved, &mut marks, second, first);
        assert!(marks.kept.contains(&7));
        assert_eq!(marks.notes.len(), 1);
    }
}
