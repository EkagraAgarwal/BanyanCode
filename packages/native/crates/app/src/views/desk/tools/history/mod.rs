//! Who wrote each line of a file and when, commit by commit, and which agent wrote what no commit
//! has yet.

mod draw;

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::Id;
use banyan_client::change::{ChangeLine, FileChange, FileStatus, LineKind};
use banyan_client::git::{Git, Scope};
use banyan_client::read::history::{self, Blame, Call, Edit, Entry, Found, Share};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Entity, ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window,
};

use super::Tool;
use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::views::desk::data::{Desk, DeskEvent, Source};
use crate::views::desk::parts::{self, Colours};

pub const TOOL: Tool = Tool {
    id: "history",
    name: "History",
    line: "Who wrote each line and when, the commits behind a file, and which agent wrote what is not committed.",
    open,
};

fn open(desk: Entity<Desk>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| History::new(desk, window, cx)).into()
}

/// How long to wait after a session event before looking for new edits, so that streaming text
/// does not start a search per word.
const SETTLE: Duration = Duration::from_millis(1200);

/// What wrote a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    /// Index into the commits of the blame.
    Commit(usize),
    /// Index into the sessions of the page.
    Agent(usize),
    Unfound,
}

/// A row while there is no room for names beside the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Name(usize),
    Line(usize),
}

/// One stop on the way back through time. No entry stands for the changes on disk.
struct Step {
    entry: Option<Entry>,
    change: Option<FileChange>,
}

/// The repository's files, read again whenever the desk reloads.
#[derive(Default)]
struct Survey {
    changes: Vec<FileChange>,
    files: Vec<String>,
}

struct Page {
    path: String,
    /// The step whose changes are taken back, or nothing for the file as it is now.
    before: Option<usize>,
    /// The file is not on disk any more, so the last commit is the newest there is.
    gone: bool,
    steps: Arc<Vec<Step>>,
    blame: Blame,
    by: Vec<By>,
    found: Vec<Option<Found>>,
    edits: Vec<Edit>,
    sessions: Vec<Id>,
    blocks: Vec<Range<usize>>,
    block_of: Vec<usize>,
    rows: Vec<Row>,
    shares: Vec<Share>,
    /// Author names, oldest commit first, and the colour number of each.
    authors: Vec<String>,
    slots: Vec<usize>,
    /// Characters in the longest line.
    widest: usize,
}

/// What one step changed in this file.
struct Detail {
    step: usize,
    /// Other files in the same commit.
    others: usize,
    lines: Vec<DetailLine>,
    widest: usize,
}

enum DetailLine {
    Hunk(SharedString),
    Line(ChangeLine),
}

pub struct History {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    survey: Option<Arc<Survey>>,
    path: Option<String>,
    before: Option<usize>,
    page: Option<Arc<Page>>,
    error: Option<SharedString>,
    generation: u64,
    detail: Option<Result<Arc<Detail>, SharedString>>,
    picked: Option<usize>,
    detail_generation: u64,
    colours: Arc<Colours>,
    detail_colours: Arc<Colours>,
    /// The palette the colours above were made with.
    tint: Option<Palette>,
    /// The edits the page was matched with, to notice new ones.
    known: Vec<String>,
    waiting: bool,
    reveal: bool,
    hover: Option<By>,
    /// Pixels the code is moved to the left. The names beside it stay in place.
    shift: f32,
    width: f32,
    /// In a narrow window the file list takes the place of the file.
    picking: bool,
    filter: Entity<InputState>,
    file_scroll: UniformListScrollHandle,
    code_scroll: UniformListScrollHandle,
    step_scroll: UniformListScrollHandle,
    detail_scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl History {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files"));
        let subscriptions = vec![
            cx.subscribe(&desk, |this, _, event, cx| match event {
                DeskEvent::Changes => {
                    this.survey = None;
                    this.follow(cx);
                    this.load(cx);
                }
                DeskEvent::File => {
                    this.reveal = true;
                    if this.follow(cx) {
                        this.load(cx);
                    }
                    this.show_line(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&filter, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&state, |this, _, signal, cx| {
                use banyan_client::Change;
                if matches!(signal, Signal::Store(Change::Message { .. } | Change::Transcript(_))) {
                    this.settle(cx);
                }
            }),
        ];
        let mut this = Self {
            desk,
            state,
            survey: None,
            path: None,
            before: None,
            page: None,
            error: None,
            generation: 0,
            detail: None,
            picked: None,
            detail_generation: 0,
            colours: Arc::default(),
            detail_colours: Arc::default(),
            tint: None,
            known: Vec::new(),
            waiting: false,
            reveal: true,
            hover: None,
            shift: 0.0,
            width: 800.0,
            picking: false,
            filter,
            file_scroll: UniformListScrollHandle::new(),
            code_scroll: UniformListScrollHandle::new(),
            step_scroll: UniformListScrollHandle::new(),
            detail_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.follow(cx);
        this.load(cx);
        this
    }

    /// Takes over the desk's open file. Says whether it is another one.
    fn follow(&mut self, cx: &App) -> bool {
        let file = self.desk.read(cx).file.clone();
        if file.is_none() || self.path == file {
            return false;
        }
        self.path = file;
        self.before = None;
        self.page = None;
        self.error = None;
        self.picking = false;
        self.shift = 0.0;
        self.unpick();
        true
    }

    fn unpick(&mut self) {
        self.picked = None;
        self.detail = None;
        self.detail_generation += 1;
    }

    /// The finished edits of the open session to this file.
    fn calls(&self, path: &str, cx: &App) -> Vec<Call> {
        let state = self.state.read(cx);
        let old = self.desk.read(cx).change(path).and_then(|change| change.old_path.clone());
        let paths: Vec<&str> = std::iter::once(path).chain(old.as_deref()).collect();
        history::calls(&state.store, &state.family(), &paths)
    }

    /// Looks for new edits once the session has been quiet for a moment.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.waiting || self.page.is_none() || !self.desk.read(cx).visible(cx) {
            return;
        }
        self.waiting = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.waiting = false;
                let Some(path) = this.path.clone() else { return };
                if ids(&this.calls(&path, cx)) != this.known {
                    this.survey = None;
                    this.load(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let desk = self.desk.read(cx);
        let Some(git) = desk.git.clone() else { return };
        // Uncommitted changes decide which lines are new, whatever the desk compares with.
        let changes = (desk.source == Source::Uncommitted).then(|| desk.changes.clone());
        self.generation += 1;
        let generation = self.generation;
        let path = self.path.clone();
        let calls = path.as_deref().map(|path| self.calls(path, cx)).unwrap_or_default();
        self.known = ids(&calls);
        let survey = self.survey.clone();
        let steps =
            self.page.as_ref().filter(|page| survey.is_some() && Some(&page.path) == path.as_ref()).map(|page| {
                // Commits do not change while the user steps through them.
                page.steps.clone()
            });
        let before = self.before.map(|step| self.page.as_ref().and_then(|page| page.steps.get(step)?.commit()));
        let state = self.state.read(cx);
        let (demo, directory) = (state.demo.is_some(), state.directory.clone());
        let p = Palette::of(cx);
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let survey = match survey {
                        Some(survey) => survey,
                        None => {
                            let changes = match changes {
                                Some(changes) => changes.to_vec(),
                                None => git.changes(Scope::Uncommitted).unwrap_or_default(),
                            };
                            Arc::new(Survey { changes, files: git.files()? })
                        }
                    };
                    let Some(path) = path else { return Ok((survey, None)) };
                    // The demo's session names a folder that only exists in its story.
                    let roots = if demo { vec![directory] } else { history::roots(&git, &directory) };
                    let page = read(&git, &survey, path, before, steps, &calls, &roots);
                    let page = page.map(|page| {
                        let colours = parts::colours(&page.blame.text(), &page.path, p);
                        (Arc::new(page), colours)
                    });
                    Ok::<_, String>((survey, Some(page)))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.install(found, p, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::type_complexity, reason = "the answer of one worker, taken apart right here")]
    fn install(
        &mut self,
        found: Result<(Arc<Survey>, Option<Result<(Arc<Page>, Colours), String>>), String>,
        p: Palette,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let (survey, page) = match found {
            Ok(found) => found,
            Err(error) => {
                self.error = Some(error.into());
                return;
            }
        };
        let first = survey.changes.first().map(|change| change.path.clone()).or(survey.files.first().cloned());
        self.survey = Some(survey);
        match page {
            Some(Ok((page, colours))) => {
                self.error = None;
                self.before = page.before;
                let picked = self.picked.and_then(|step| Some(self.page.as_ref()?.steps.get(step)?.commit()));
                self.picked = picked.and_then(|commit| page.steps.iter().position(|step| step.commit() == commit));
                self.colours = Arc::new(colours);
                self.tint = Some(p);
                self.page = Some(page);
                self.show_line(cx);
                if let Some(step) = self.picked {
                    self.pick(step, cx);
                }
            }
            Some(Err(error)) => {
                self.page = None;
                self.error = Some(error.into());
            }
            None => {
                if let Some(first) = first {
                    self.desk.update(cx, |desk, cx| desk.open(first, None, cx));
                }
            }
        }
    }

    fn show_line(&mut self, cx: &App) {
        let (Some(page), Some(line)) = (&self.page, self.desk.read(cx).line) else { return };
        if !self.reveal || page.before.is_some() {
            return;
        }
        self.reveal = false;
        let line = (line as usize).saturating_sub(1);
        let row =
            if self.beside() { line } else { page.rows.iter().position(|row| *row == Row::Line(line)).unwrap_or(line) };
        self.code_scroll.scroll_to_item(row, ScrollStrategy::Center);
    }

    /// Shows the file without a step and everything after it. Nothing brings back the present.
    fn step_to(&mut self, before: Option<usize>, cx: &mut Context<Self>) {
        self.before = before;
        self.unpick();
        self.load(cx);
        cx.notify();
    }

    /// Opens what one step changed in this file.
    fn pick(&mut self, step: usize, cx: &mut Context<Self>) {
        let (Some(page), Some(git)) = (self.page.clone(), self.desk.read(cx).git.clone()) else { return };
        if self.picked != Some(step) {
            self.detail = None;
            self.shift = 0.0;
            self.detail_scroll = UniformListScrollHandle::new();
        }
        self.picked = Some(step);
        self.picking = false;
        self.detail_generation += 1;
        let generation = self.detail_generation;
        let p = Palette::of(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let detail = detail(&git, &page, step)?;
                    let colours = detail_colours(&detail, &page.path, p);
                    Ok::<_, String>((Arc::new(detail), colours))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.detail_generation != generation {
                    return;
                }
                this.detail = Some(match found {
                    Ok((detail, colours)) => {
                        this.detail_colours = Arc::new(colours);
                        Ok(detail)
                    }
                    Err(error) => Err(error.into()),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Makes the syntax colours again after the user picked another scheme.
    fn recolour(&mut self, p: Palette, cx: &mut Context<Self>) {
        if self.tint == Some(p) {
            return;
        }
        let Some(page) = self.page.clone() else { return };
        self.tint = Some(p);
        let detail = self.detail.as_ref().and_then(|detail| detail.as_ref().ok()).cloned();
        let generations = (self.generation, self.detail_generation);
        cx.spawn(async move |this, cx| {
            let (code, lines) = cx
                .background_executor()
                .spawn(async move {
                    let code = parts::colours(&page.blame.text(), &page.path, p);
                    (code, detail.map(|detail| detail_colours(&detail, &page.path, p)))
                })
                .await;
            this.update(cx, |this, cx| {
                // A newer page or detail came with its own colours.
                if this.generation == generations.0 {
                    this.colours = Arc::new(code);
                }
                if let Some(lines) = lines.filter(|_| this.detail_generation == generations.1) {
                    this.detail_colours = Arc::new(lines);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn ids(calls: &[Call]) -> Vec<String> {
    calls.iter().map(|call| call.part.id.clone()).collect()
}

fn read(
    git: &Git,
    survey: &Survey,
    path: String,
    before: Option<Option<String>>,
    steps: Option<Arc<Vec<Step>>>,
    calls: &[Call],
    roots: &[String],
) -> Result<Page, String> {
    let change = survey.changes.iter().find(|change| change.path == path);
    let old = change.and_then(|change| change.old_path.clone());
    let gone = !git.root.join(&path).is_file();
    if gone && !history::committed(git, &path) {
        return Err(format!("{path} is not in the repository on disk. Pick another file."));
    }
    let steps = match steps {
        Some(steps) => steps,
        None => {
            // A rename that is not committed yet has its past under the old name.
            let entries = history::log(git, old.as_deref().unwrap_or(&path))?;
            let fresh = (change.is_some() || gone).then(|| Step { entry: None, change: change.cloned() });
            Arc::new(
                fresh.into_iter().chain(entries.into_iter().map(|e| Step { entry: Some(e), change: None })).collect(),
            )
        }
    };
    // Found again by commit, because a new commit moves every step down.
    let before = before.and_then(|commit| steps.iter().position(|step| step.commit() == commit)).or(gone.then_some(0));
    let blame = match before {
        None => history::blame(git, &path, old.as_deref(), None)?,
        Some(ix) => {
            let (revision, name) = steps
                .get(ix)
                .map_or(Some(("HEAD".into(), path.clone())), |step| step.before(&path))
                .ok_or("There is nothing before this commit. It added the file.")?;
            history::blame(git, &name, None, Some(&revision))?
        }
    };
    let paths: Vec<&str> = std::iter::once(path.as_str()).chain(old.as_deref()).collect();
    let edits = if before.is_none() { history::edits(calls, roots, &paths) } else { Vec::new() };
    let found = history::attribute(&blame, &edits);
    Ok(Page::new(path, before, gone, steps, blame, edits, found))
}

impl Step {
    /// What names this step across reloads. Nothing for the changes on disk.
    fn commit(&self) -> Option<String> {
        self.entry.as_ref().map(|entry| entry.commit.id.clone())
    }

    /// The revision and file name to look at to see the file before this step.
    fn before(&self, path: &str) -> Option<(String, String)> {
        if let Some(entry) = &self.entry {
            return entry.before();
        }
        if self.change.as_ref().is_some_and(|change| change.status == FileStatus::Added) {
            return None;
        }
        let old = self.change.as_ref().and_then(|change| change.old_path.clone());
        Some(("HEAD".into(), old.unwrap_or_else(|| path.to_owned())))
    }
}

impl Page {
    fn new(
        path: String,
        before: Option<usize>,
        gone: bool,
        steps: Arc<Vec<Step>>,
        blame: Blame,
        edits: Vec<Edit>,
        found: Vec<Option<Found>>,
    ) -> Self {
        let mut sessions: Vec<Id> = Vec::new();
        let by: Vec<By> = blame
            .lines
            .iter()
            .zip(&found)
            .map(|(line, found)| {
                if let Some(commit) = line.commit {
                    return By::Commit(commit);
                }
                let Some(edit) = found.and_then(|found| edits.get(found.edit)) else { return By::Unfound };
                let known = sessions.iter().position(|id| *id == edit.session);
                By::Agent(known.unwrap_or_else(|| {
                    sessions.push(edit.session.clone());
                    sessions.len() - 1
                }))
            })
            .collect();
        let blocks = history::blocks(&by);
        let block_of = blocks.iter().enumerate().flat_map(|(ix, block)| block.clone().map(move |_| ix)).collect();
        let rows = blocks
            .iter()
            .enumerate()
            .flat_map(|(ix, block)| std::iter::once(Row::Name(ix)).chain(block.clone().map(Row::Line)))
            .collect();
        let mut authors: Vec<String> = Vec::new();
        let past = steps.iter().rev().filter_map(|step| step.entry.as_ref()).map(|entry| &entry.commit);
        for commit in past.chain(&blame.commits) {
            if !authors.contains(&commit.author) {
                authors.push(commit.author.clone());
            }
        }
        Self {
            slots: history::slots(&authors, draw::AUTHOR_COLOURS),
            authors,
            shares: history::shares(&blame),
            widest: blame.lines.iter().map(|line| line.text.chars().count()).max().unwrap_or(0),
            path,
            before,
            gone,
            steps,
            by,
            found,
            edits,
            sessions,
            blocks,
            block_of,
            rows,
            blame,
        }
    }

    /// The step a commit of the blame belongs to.
    fn step_of(&self, commit: usize) -> Option<usize> {
        let id = &self.blame.commits.get(commit)?.id;
        self.steps.iter().position(|step| step.entry.as_ref().is_some_and(|entry| entry.commit.id == *id))
    }
}

fn detail(git: &Git, page: &Page, step: usize) -> Result<Detail, String> {
    let step_ix = step;
    let step = page.steps.get(step).ok_or("That commit is not in the list any more.")?;
    let (change, others) = match &step.entry {
        None => (step.change.clone(), 0),
        Some(entry) => {
            let mut changes = git.commit_changes(&entry.commit.id)?;
            let at = changes.iter().position(|change| change.path == entry.path);
            let change = at.map(|at| changes.swap_remove(at));
            (change, changes.len())
        }
    };
    let change = change.ok_or("This commit joined two branches and changed nothing in this file by itself.")?;
    if change.binary {
        return Err("This is not a text file, so there are no lines to show.".into());
    }
    let mut lines = Vec::new();
    for hunk in change.hunks {
        let place = format!("Line {}", hunk.new_start);
        let title = if hunk.section.is_empty() { place } else { format!("{place}, in {}", hunk.section) };
        lines.push(DetailLine::Hunk(title.into()));
        lines.extend(hunk.lines.into_iter().map(DetailLine::Line));
    }
    if lines.is_empty() {
        return Err("Only the name or the mode of the file changed.".into());
    }
    let count = |line: &DetailLine| if let DetailLine::Line(line) = line { line.text.chars().count() } else { 0 };
    Ok(Detail { step: step_ix, others, widest: lines.iter().map(count).max().unwrap_or(0), lines })
}

/// Colours for a diff. Old and new text are parsed apart, because mixed they are not valid code.
fn detail_colours(detail: &Detail, path: &str, p: Palette) -> Colours {
    let mut colours: Colours = vec![Vec::new(); detail.lines.len()];
    for skipped in [LineKind::Added, LineKind::Removed] {
        let shown = detail.lines.iter().enumerate().filter_map(|(ix, line)| match line {
            DetailLine::Line(line) if line.kind != skipped => Some((ix, line.text.as_str())),
            _ => None,
        });
        let (places, texts): (Vec<usize>, Vec<&str>) = shown.unzip();
        for (ix, spans) in places.into_iter().zip(parts::colours(&texts.join("\n"), path, p)) {
            colours[ix] = spans;
        }
    }
    colours
}
