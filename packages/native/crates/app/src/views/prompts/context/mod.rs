//! Picks exact pieces of files, changes and command output, and shows what they weigh.

mod panes;
mod tray;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use banyan_client::api::DiffMode;
use banyan_client::model::MessageBody;
use banyan_client::prompts::Size;
use banyan_client::prompts::context::{self as logic, Fresh, Hunk, Output, Part, Piece, Secret, Source, Span};
use banyan_client::store::Change;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle,
    Window,
};

use super::{Desk, DeskEvent};
use crate::state::{AppState, Signal, now};

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "context",
    name: "Add context",
    about: "Pick exact lines, changes and output for the prompt, and see how much each adds.",
    group: super::Group::Add,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

/// Typing and streaming settle this long before the work they cause.
const SETTLE: Duration = Duration::from_millis(180);
const RESULTS: u32 = 80;
/// Lines kept around an error.
const AROUND: usize = 2;
/// A bigger file is no context for a prompt, and would only fill the memory.
const LARGEST: usize = 20 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Files,
    Changes,
    Output,
}

#[derive(Clone, Debug, PartialEq)]
enum Load {
    Loading,
    Ready,
    Failed(SharedString),
}

/// Lines ready to show, with a running count of their characters.
#[derive(Default)]
struct Text {
    lines: Vec<String>,
    /// Characters before each line, line breaks included.
    before: Vec<usize>,
    errors: Vec<Span>,
}

impl Text {
    fn new(lines: Vec<String>, errors: Vec<Span>) -> Self {
        let mut total = 0;
        let mut before = Vec::with_capacity(lines.len() + 1);
        before.push(0);
        for line in &lines {
            total += line.chars().count() + 1;
            before.push(total);
        }
        Self { lines, before, errors }
    }

    fn all(&self) -> Option<Span> {
        (!self.lines.is_empty()).then(|| Span::new(1, self.lines.len()))
    }

    /// What some lines weigh once they are in the prompt.
    fn size(&self, span: Span, source: &Source) -> Size {
        let inside = self.before[span.last.min(self.lines.len())].saturating_sub(self.before[span.first - 1]);
        let around = Size::of(&source.block("")).characters;
        let characters = inside.saturating_sub(1) + around;
        Size { characters, lines: span.count(), tokens: characters.div_ceil(4) }
    }
}

/// A file or an output whose lines are on screen.
struct Open {
    /// The file's path or the output's command.
    name: String,
    load: Load,
    text: Arc<Text>,
    selected: Option<Span>,
    /// Where the selection started, which stays put while the other end moves.
    anchor: usize,
    dragging: bool,
    scroll: UniformListScrollHandle,
}

impl Open {
    fn new(name: String, selected: Option<Span>) -> Self {
        Self {
            name,
            load: Load::Loading,
            text: Arc::default(),
            selected,
            anchor: selected.map_or(1, |span| span.first),
            dragging: false,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn select(&mut self, line: usize, extend: bool) {
        if !extend || self.selected.is_none() {
            self.anchor = line;
        }
        self.selected = Some(Span::new(self.anchor, line));
    }

    fn source(&self, tab: Tab, span: Span) -> Source {
        if tab == Tab::Files {
            return Source::file(&self.name, span, self.text.lines.len());
        }
        let part = if self.text.all() == Some(span) { Part::All } else { Part::Lines(span) };
        Source::output(&self.name, part)
    }
}

struct Changed {
    path: String,
    hunks: Vec<Hunk>,
    status: SharedString,
}

#[derive(Default)]
struct Changes {
    load: Option<Load>,
    files: Vec<Changed>,
    ticked: HashSet<(usize, usize)>,
    /// Hunks whose lines show.
    unfolded: HashSet<(usize, usize)>,
    rows: Vec<Row>,
}

#[derive(Clone, Copy)]
enum Row {
    File(usize),
    Hunk(usize, usize),
    Line(usize, usize, usize),
}

/// Pieces that wait for the user's word because of what is in them.
struct Pending {
    parts: Vec<(Source, String)>,
    /// The piece this replaces.
    instead: Option<Piece>,
    secrets: Vec<(usize, Secret)>,
}

/// A piece as it stands in the draft.
struct Held {
    piece: Piece,
    size: Size,
}

#[derive(Clone)]
enum Checked {
    Done(Fresh),
    Failed(SharedString),
}

pub struct View {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    tab: Tab,
    query: Entity<InputState>,
    found: Vec<SharedString>,
    /// The results are what the session used, because nothing was searched for.
    recent: bool,
    find_error: Option<SharedString>,
    finding: Option<Task<()>>,
    file: Option<Open>,
    changes: Changes,
    outputs: Vec<Output>,
    output: Option<Open>,
    pending: Option<Pending>,
    held: Vec<Held>,
    checked: HashMap<String, Checked>,
    checking: Option<Task<()>>,
    /// What each tab waits for, so opening another does not drop it.
    reading: [Option<Task<()>>; 3],
    settling: Option<Task<()>>,
    tray_open: bool,
    /// Too low for lists that scroll by themselves.
    short: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find a file, such as session.ts:12-40"));
        let subscriptions = vec![
            cx.subscribe(&query, |this, _, event, cx| match event {
                InputEvent::Change => this.search(cx),
                InputEvent::PressEnter { .. } => {
                    if let Some(path) = this.found.first().cloned() {
                        this.open_file(&path, cx);
                    }
                }
                _ => {}
            }),
            cx.subscribe(&desk, |this, _, event, cx| match event {
                DeskEvent::Draft => this.read_draft(cx),
                DeskEvent::Session => this.start_over(cx),
                DeskEvent::Handed(_) => {}
            }),
            cx.subscribe(&state, |this, _, signal, cx| this.on_signal(signal, cx)),
        ];
        let mut view = Self {
            desk,
            state,
            tab: Tab::Files,
            query,
            found: Vec::new(),
            recent: true,
            find_error: None,
            finding: None,
            file: None,
            changes: Changes::default(),
            outputs: Vec::new(),
            output: None,
            pending: None,
            held: Vec::new(),
            checked: HashMap::new(),
            checking: None,
            reading: [None, None, None],
            settling: None,
            tray_open: true,
            short: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        view.search(cx);
        view.load_outputs(cx);
        view.read_draft(cx);
        view
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.file = None;
        self.output = None;
        self.pending = None;
        self.changes = Changes::default();
        self.checked.clear();
        self.search(cx);
        self.load_outputs(cx);
        if self.tab == Tab::Changes {
            self.load_changes(cx);
        }
        self.read_draft(cx);
    }

    fn on_signal(&mut self, signal: &Signal, cx: &mut Context<Self>) {
        if !self.desk.read(cx).is_open(cx) {
            return;
        }
        let shown = self.state.read(cx).shown().cloned();
        match signal {
            Signal::Connection => {
                self.search(cx);
                self.load_outputs(cx);
                self.check_again(cx);
                if self.tab == Tab::Changes {
                    self.load_changes(cx);
                }
            }
            Signal::Store(Change::Files) => {
                self.checked.clear();
                self.read_draft(cx);
                if self.tab == Tab::Changes && self.changes.ticked.is_empty() {
                    self.load_changes(cx);
                }
            }
            Signal::Store(Change::Transcript(session) | Change::Message { session, .. })
                if Some(session) == shown.as_ref() && self.settling.is_none() =>
            {
                self.settling = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SETTLE * 4).await;
                    this.update(cx, |this, cx| {
                        this.settling = None;
                        this.load_outputs(cx);
                        if this.recent {
                            this.search(cx);
                        }
                    })
                    .ok();
                }));
            }
            _ => {}
        }
    }

    fn show(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Changes {
            self.load_changes(cx);
        }
        cx.notify();
    }

    fn open(&self) -> Option<&Open> {
        match self.tab {
            Tab::Files => self.file.as_ref(),
            Tab::Output => self.output.as_ref(),
            Tab::Changes => None,
        }
    }

    fn open_mut(&mut self) -> Option<&mut Open> {
        match self.tab {
            Tab::Files => self.file.as_mut(),
            Tab::Output => self.output.as_mut(),
            Tab::Changes => None,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Files => self.file = None,
            Tab::Output => self.output = None,
            Tab::Changes => {}
        }
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let typed = self.query.read(cx).value();
        let (query, _) = logic::query(&typed);
        let state = self.state.read(cx);
        self.find_error = None;
        self.recent = query.is_empty();
        if query.is_empty() {
            self.finding = None;
            let messages = state.shown().and_then(|id| state.store.transcript(id)).map(|t| t.messages.as_slice());
            let mut paths = logic::touched(messages.unwrap_or_default(), &state.directory, 40);
            if let Some(seed) = &state.demo {
                paths.retain(|path| seed.files.iter().any(|file| file.path == *path));
                let missing = logic::SAMPLED.iter().filter(|path| !paths.iter().any(|p| p == *path));
                let missing: Vec<String> = missing.map(ToString::to_string).collect();
                paths.extend(missing);
            }
            self.found = paths.into_iter().map(SharedString::from).collect();
            return cx.notify();
        }
        if let Some(seed) = &state.demo {
            let found = logic::search(seed.files.iter().map(|file| file.path.as_str()), query, RESULTS as usize);
            self.found = found.into_iter().map(|path| path.to_owned().into()).collect();
            return cx.notify();
        }
        let Some(api) = state.api.clone() else {
            self.found.clear();
            self.find_error = Some("Waiting for the BanyanCode service.".into());
            return cx.notify();
        };
        let (directory, query) = (state.directory.clone(), query.to_owned());
        self.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let answer = api.fs_find(&directory, &query, RESULTS).await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(entries) => {
                        let files = entries.into_iter().filter(|entry| entry.kind != "directory");
                        this.found = files.map(|entry| entry.path.replace('\\', "/").into()).collect();
                    }
                    Err(error) => {
                        this.found.clear();
                        this.find_error = Some(format!("Could not search the files: {error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn open_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let typed = self.query.read(cx).value();
        let (_, span) = logic::query(&typed);
        self.file = Some(Open::new(path.to_owned(), span));
        self.pending = None;
        cx.notify();
        let path = path.to_owned();
        let read = self.read_file(&path, cx);
        self.reading[Tab::Files as usize] = Some(cx.spawn(async move |this, cx| {
            let answer = match read.await {
                Ok(lines) => cx.background_executor().spawn(async move { Ok(Text::new(lines, Vec::new())) }).await,
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                let Some(open) = this.file.as_mut().filter(|open| open.name == path) else { return };
                install(open, answer);
                cx.notify();
            })
            .ok();
        }));
    }

    /// A project file's lines. The demo has text for a few of its files only.
    fn read_file(&self, path: &str, cx: &App) -> Task<Result<Vec<String>, SharedString>> {
        let state = self.state.read(cx);
        if state.demo.is_some() {
            let text = logic::sample(path).map(logic::lines).ok_or_else(|| {
                SharedString::from(format!("The demo has no text for this file. Try {}.", logic::SAMPLED.join(", ")))
            });
            return Task::ready(text);
        }
        let Some(api) = &state.api else {
            return Task::ready(Err("Waiting for the BanyanCode service. Try again when it is connected.".into()));
        };
        let request = api.fs_read(&state.directory, path);
        let background = cx.background_executor().clone();
        cx.background_executor().spawn(async move {
            let text =
                request.await.map_err(|error| SharedString::from(format!("Could not read the file: {error}")))?;
            if text.len() > LARGEST {
                return Err("This file is too big for a prompt. Pick another one, or paste the part you need.".into());
            }
            if text.contains('\0') {
                return Err("This is not a text file, so there are no lines to pick.".into());
            }
            Ok(background.spawn(async move { logic::lines(&text) }).await)
        })
    }

    fn load_changes(&mut self, cx: &mut Context<Self>) {
        let read = self.read_changes(cx);
        if self.changes.load.is_none() {
            self.changes.load = Some(Load::Loading);
        }
        cx.notify();
        self.reading[Tab::Changes as usize] = Some(cx.spawn(async move |this, cx| {
            let answer = read.await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(files) => {
                        let same = files.len() == this.changes.files.len()
                            && files
                                .iter()
                                .zip(&this.changes.files)
                                .all(|(a, b)| a.path == b.path && a.hunks == b.hunks);
                        this.changes.load = Some(Load::Ready);
                        if !same {
                            this.changes.files = files;
                            this.changes.ticked.clear();
                            this.changes.unfolded.clear();
                        }
                    }
                    Err(error) => {
                        this.changes = Changes { load: Some(Load::Failed(error)), ..Default::default() };
                    }
                }
                this.changes.lay_out();
                cx.notify();
            })
            .ok();
        }));
    }

    fn read_changes(&self, cx: &App) -> Task<Result<Vec<Changed>, SharedString>> {
        let state = self.state.read(cx);
        let parse = |diffs: Vec<banyan_client::model::FileDiff>| -> Vec<Changed> {
            let changed = diffs.into_iter().map(|diff| Changed {
                hunks: logic::hunks(&diff.patch),
                path: diff.file.replace('\\', "/"),
                status: match diff.status.as_str() {
                    "added" => "new",
                    "deleted" => "deleted",
                    _ => "",
                }
                .into(),
            });
            changed.collect()
        };
        if let Some(seed) = &state.demo {
            return Task::ready(Ok(parse(seed.diffs.clone())));
        }
        let Some(api) = &state.api else {
            return Task::ready(Err("Waiting for the BanyanCode service. Try again when it is connected.".into()));
        };
        let request = api.vcs_diff(&state.directory, DiffMode::Working, Some(3));
        cx.background_executor().spawn(async move {
            let diffs = request.await;
            diffs.map(parse).map_err(|error| format!("Could not load the changes: {error}").into())
        })
    }

    fn load_outputs(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let messages = state.shown().and_then(|id| state.store.transcript(id)).map(|t| t.messages.as_slice());
        self.outputs = logic::outputs(messages.unwrap_or_default());
        if state.demo.is_some() {
            self.outputs.insert(0, logic::sample_output(now()));
        }
        cx.notify();
    }

    fn open_output(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(output) = self.outputs.get(ix) else { return };
        let (id, text) = (output.id.clone(), output.text.clone());
        self.output = Some(Open::new(output.command.clone(), None));
        self.pending = None;
        cx.notify();
        let read = cx.background_executor().spawn(async move {
            let lines = logic::clean(&text);
            let errors = logic::error_lines(&lines, AROUND);
            Text::new(lines, errors)
        });
        self.reading[Tab::Output as usize] = Some(cx.spawn(async move |this, cx| {
            let text = read.await;
            this.update(cx, |this, cx| {
                let there = this.outputs.iter().any(|output| output.id == id);
                if let Some(open) = this.output.as_mut().filter(|_| there) {
                    install(open, Ok(text));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The picked lines, or all of them when none are.
    fn picked(&self) -> Option<(Source, Span)> {
        let open = self.open().filter(|open| open.load == Load::Ready)?;
        let span = open.selected.or(open.text.all())?;
        Some((open.source(self.tab, span), span))
    }

    fn add_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((source, span)) = self.picked() else { return };
        let Some(open) = self.open() else { return };
        let body = span.of(&open.text.lines).join("\n");
        self.offer(vec![(source, body)], None, window, cx);
    }

    fn add_errors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((source, body)) = self.errors() else { return };
        self.offer(vec![(source, body)], None, window, cx);
    }

    fn errors(&self) -> Option<(Source, String)> {
        let open = self.output.as_ref().filter(|open| !open.text.errors.is_empty())?;
        let body = logic::gather(&open.text.lines, &open.text.errors);
        Some((Source::output(&open.name, Part::Errors), body))
    }

    /// The ticked hunks, one part for each file.
    fn ticked(&self) -> Vec<(Source, String)> {
        let files = self.changes.files.iter().enumerate();
        files
            .filter_map(|(file, changed)| {
                let hunks = changed.hunks.iter().enumerate();
                let hunks =
                    hunks.filter(|(hunk, _)| self.changes.ticked.contains(&(file, *hunk))).map(|(_, hunk)| hunk);
                let body = logic::chosen(hunks);
                (!body.is_empty()).then(|| (Source::Changes { path: changed.path.clone() }, body))
            })
            .collect()
    }

    fn add_ticked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parts = self.ticked();
        self.offer(parts, None, window, cx);
    }

    /// Puts pieces in the draft, unless something in them needs the user's word first.
    fn offer(
        &mut self,
        parts: Vec<(Source, String)>,
        instead: Option<Piece>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let secrets: Vec<(usize, Secret)> = parts
            .iter()
            .enumerate()
            .flat_map(|(ix, (_, body))| logic::secrets(body).into_iter().map(move |secret| (ix, secret)))
            .collect();
        if !secrets.is_empty() {
            self.pending = Some(Pending { parts, instead, secrets });
            return cx.notify();
        }
        self.put(&parts, instead.as_ref(), window, cx);
    }

    fn settle_pending(&mut self, blank: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut pending) = self.pending.take() else { return };
        if blank {
            for (_, body) in &mut pending.parts {
                *body = logic::blank(body);
            }
        }
        self.put(&pending.parts, pending.instead.as_ref(), window, cx);
    }

    fn put(
        &mut self,
        parts: &[(Source, String)],
        instead: Option<&Piece>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending = None;
        cx.notify();
        let draft = self.desk.read(cx).text(cx);
        if let Some(piece) = instead {
            let Some((source, body)) = parts.first() else { return };
            let note = match logic::swapped(&draft, piece, &source.block(body)) {
                Some(text) => {
                    self.desk.update(cx, |desk, cx| desk.set_text(text, window, cx));
                    format!("Refreshed {}, {}", source.title(), source.detail())
                }
                None => "That piece is not in the prompt any more.".to_owned(),
            };
            return self.say(note, cx);
        }
        let there = logic::find(&draft);
        let blocks: Vec<String> = parts.iter().map(|(source, body)| source.block(body)).collect();
        let fresh: Vec<&String> =
            blocks.iter().filter(|block| !there.iter().any(|piece| piece.text == **block)).collect();
        if fresh.is_empty() {
            return self.say("That is in the prompt already.", cx);
        }
        let text = fresh.iter().map(|block| block.as_str()).collect::<Vec<_>>().join("\n\n");
        let what = match parts {
            [(source, _)] => format!("{}, {}", source.title(), source.detail()),
            _ => format!("changes of {} files", fresh.len()),
        };
        let note = format!("Added {what}. {}", Size::of(&text).label());
        self.desk.update(cx, |desk, cx| desk.add(&text, window, cx));
        self.say(note, cx);
        self.changes.ticked.clear();
        self.tray_open = !self.short;
    }

    fn remove(&mut self, piece: &Piece, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.desk.read(cx).text(cx);
        let Some(text) = logic::without(&draft, piece) else {
            return self.say("That piece is not in the prompt any more.", cx);
        };
        self.desk.update(cx, |desk, cx| desk.set_text(text, window, cx));
        self.say(format!("Took out {}, {}", piece.source.title(), piece.source.detail()), cx);
    }

    /// Speaks after the draft's own change events, which clear the desk's last word.
    fn say(&self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        let (desk, note) = (self.desk.downgrade(), note.into());
        cx.defer(move |cx| {
            desk.update(cx, |desk, cx| desk.say(note, cx)).ok();
        });
    }

    fn refresh(&mut self, piece: &Piece, source: Source, body: String, window: &mut Window, cx: &mut Context<Self>) {
        self.offer(vec![(source, body)], Some(piece.clone()), window, cx);
    }

    /// Finds the pieces in the draft again and checks the ones not checked yet.
    fn read_draft(&mut self, cx: &mut Context<Self>) {
        let draft = self.desk.read(cx).text(cx);
        let read = cx.background_executor().spawn(async move {
            let held = logic::find(&draft).into_iter().map(|piece| Held { size: Size::of(&piece.text), piece });
            held.collect::<Vec<_>>()
        });
        self.checking = Some(cx.spawn(async move |this, cx| {
            let held = read.await;
            let checks = this.update(cx, |this, cx| {
                this.checked.retain(|text, _| held.iter().any(|held| held.piece.text == *text));
                this.held = held;
                cx.notify();
                this.checks(cx)
            });
            let Ok(checks) = checks else { return };
            for check in checks {
                let done = check.await;
                let shown = this.update(cx, |this, cx| {
                    this.checked.extend(done);
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        }));
    }

    fn check_again(&mut self, cx: &mut Context<Self>) {
        self.checked.clear();
        self.read_draft(cx);
    }

    /// One look at each file, however many pieces come from it.
    fn checks(&self, cx: &App) -> Vec<Task<Vec<(String, Checked)>>> {
        let mut files: HashMap<String, Vec<Piece>> = HashMap::new();
        let mut changes = Vec::new();
        for held in &self.held {
            if self.checked.contains_key(&held.piece.text) {
                continue;
            }
            match &held.piece.source {
                Source::File { path, .. } | Source::WholeFile { path, .. } => {
                    files.entry(path.clone()).or_default().push(held.piece.clone());
                }
                Source::Changes { .. } => changes.push(held.piece.clone()),
                Source::Output { .. } => {}
            }
        }
        let mut tasks: Vec<_> = files
            .into_iter()
            .map(|(path, pieces)| {
                let read = self.read_file(&path, cx);
                cx.background_executor().spawn(async move {
                    let now = read.await;
                    let check = |piece: Piece| {
                        let checked = match &now {
                            Ok(now) => Checked::Done(logic::against_file(&piece.source, &piece.body, now)),
                            Err(error) => Checked::Failed(error.clone()),
                        };
                        (piece.text, checked)
                    };
                    pieces.into_iter().map(check).collect()
                })
            })
            .collect();
        if !changes.is_empty() {
            let read = self.read_changes(cx);
            tasks.push(cx.background_executor().spawn(async move {
                let now = read.await;
                let check = |piece: Piece| {
                    let checked = match &now {
                        Ok(now) => {
                            let hunks = now.iter().find(|changed| changed.path == piece.source.title());
                            let hunks = hunks.map(|changed| changed.hunks.as_slice()).unwrap_or_default();
                            Checked::Done(logic::against_changes(&piece.source, &piece.body, hunks))
                        }
                        Err(error) => Checked::Failed(error.clone()),
                    };
                    (piece.text, checked)
                };
                changes.into_iter().map(check).collect()
            }));
        }
        tasks
    }

    /// The model that will read the prompt: its name, its window, and how much of it the session uses.
    fn window(&self, cx: &App) -> Option<(String, f64, Option<f32>)> {
        let state = self.state.read(cx);
        let shown = state.shown();
        let last = shown.and_then(|id| state.store.transcript(id)).and_then(|transcript| {
            transcript.messages.iter().rev().find_map(|message| match &message.body {
                MessageBody::Assistant(assistant) => Some(assistant.model.clone()),
                _ => None,
            })
        });
        let reference = match shown.and_then(|id| state.store.session(id)) {
            Some(session) => session.info.model.clone().or(last)?,
            None => state.new_model.clone()?,
        };
        let model = state.store.model(&reference)?;
        let name = if model.name.is_empty() { &model.id } else { &model.name };
        let used = shown.and_then(|id| state.store.context_used(id));
        Some((name.clone(), model.limit.context, used))
    }

    /// Moves the end of the selection with the arrow keys.
    fn step(&mut self, by: isize, extend: bool, cx: &mut Context<Self>) {
        let Some(open) = self.open_mut() else { return };
        let last = open.text.lines.len();
        if last == 0 {
            return;
        }
        let from = match open.selected {
            None => 0,
            Some(span) if span.first == open.anchor => span.last,
            Some(span) => span.first,
        };
        let line = from.saturating_add_signed(by).clamp(1, last);
        open.select(line, extend);
        open.scroll.scroll_to_item(line - 1, ScrollStrategy::Nearest);
        cx.notify();
    }
}

fn install(open: &mut Open, answer: Result<Text, SharedString>) {
    let text = match answer {
        Ok(text) => text,
        Err(error) => {
            open.load = Load::Failed(error);
            return;
        }
    };
    open.load = Load::Ready;
    let last = text.lines.len();
    open.selected = open
        .selected
        .filter(|span| span.first <= last)
        .map(|span| Span { first: span.first, last: span.last.min(last) });
    if let Some(span) = open.selected {
        open.scroll.scroll_to_item_strict(span.first.saturating_sub(3), ScrollStrategy::Top);
    }
    open.text = Arc::new(text);
}

impl Changes {
    fn lay_out(&mut self) {
        self.rows.clear();
        for (file, changed) in self.files.iter().enumerate() {
            self.rows.push(Row::File(file));
            for (hunk, content) in changed.hunks.iter().enumerate() {
                self.rows.push(Row::Hunk(file, hunk));
                if self.unfolded.contains(&(file, hunk)) {
                    self.rows.extend((0..content.lines.len()).map(|line| Row::Line(file, hunk, line)));
                }
            }
        }
    }

    fn unfold(&mut self, hunk: (usize, usize)) {
        if !self.unfolded.remove(&hunk) {
            self.unfolded.insert(hunk);
        }
        self.lay_out();
    }

    fn tick(&mut self, hunk: (usize, usize), on: bool) {
        if on {
            self.ticked.insert(hunk);
        } else {
            self.ticked.remove(&hunk);
        }
    }

    fn tick_file(&mut self, file: usize, on: bool) {
        let count = self.files.get(file).map_or(0, |changed| changed.hunks.len());
        for hunk in 0..count {
            self.tick((file, hunk), on);
        }
    }
}
