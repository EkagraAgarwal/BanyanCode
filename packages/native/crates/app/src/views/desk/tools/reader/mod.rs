//! Read a whole file: folds, what changed at the edge, and an outline.

mod code;
mod side;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use banyan_client::change::FileChange;
use banyan_client::git::Scope;
use banyan_client::read::reader::{self, FileRow, Files, Opened, Page, enclosing, uncover, visible};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClipboardItem, Context, Entity, FocusHandle, KeyBinding, ScrollStrategy, SharedString,
    Subscription, UniformListScrollHandle, Window, actions, canvas, div, point, px,
};

use super::{Desk, Tool};
use crate::theme::Palette;
use crate::views::desk::data::{DeskEvent, Source};
use crate::views::desk::parts::{self, Colours};
use code::Across;

pub const TOOL: Tool = Tool {
    id: "reader",
    name: "Read",
    line: "Read any file with folding, an outline and marks for what changed.",
    open,
};

fn open(desk: Entity<Desk>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Reader::new(desk, window, cx)).into()
}

actions!(
    reader,
    [NextChange, PreviousChange, FoldAll, UnfoldAll, CopyLines, LineUp, LineDown, PageUp, PageDown, Start, End]
);

/// From this width on there is room for the files and the outline beside the code.
const WIDE: f32 = 880.0;
/// Below this width the code stands alone, and a list takes its place while it is open.
const SMALL: f32 = 540.0;
/// Bytes coloured in one go. A longer file is coloured piece by piece.
const PIECE: usize = 200_000;
/// Lines kept above the one a jump goes to.
const MARGIN: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Files,
    Outline,
}

enum Shown {
    /// No file was picked yet.
    Nothing,
    Loading,
    Failed(SharedString),
    /// An empty, binary or very large file, in words.
    Closed(&'static str, SharedString),
    Page(Arc<Page>),
}

/// How a file was left, so that coming back to it finds the same place.
struct Kept {
    folded: HashSet<u32>,
    top: u32,
}

struct Reader {
    desk: Entity<Desk>,
    files: Arc<Files>,
    files_failed: Option<SharedString>,
    rows: Rc<Vec<FileRow>>,
    filter: Entity<InputState>,
    only_changed: bool,
    closed_folders: HashSet<String>,
    files_scroll: UniformListScrollHandle,
    /// The file on screen, which trails `desk.file` while a new one loads.
    path: Option<String>,
    /// The change of that file, as the desk had it when the file was read.
    change: Option<FileChange>,
    shown: Shown,
    /// Colours line by line, and the palette they were made for.
    colours: Arc<Colours>,
    painted: Option<Palette>,
    /// Lines in sight when everything is scrolled past, after folding.
    lines: Rc<Vec<u32>>,
    folded: HashSet<u32>,
    kept: HashMap<String, Kept>,
    scroll: UniformListScrollHandle,
    across: Across,
    outline_scroll: UniformListScrollHandle,
    /// The lines the person picked, in the order they were picked.
    picked: Option<(u32, u32)>,
    /// The first line in sight.
    top: u32,
    width: f32,
    pane: Pane,
    /// Whether a list stands in for the code. Only when small.
    listing: bool,
    focus: FocusHandle,
    list_generation: u64,
    page_generation: u64,
    colour_generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl Reader {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let context = Some("Reader && !Input");
        cx.bind_keys([
            KeyBinding::new("j", NextChange, context),
            KeyBinding::new("k", PreviousChange, context),
            KeyBinding::new("[", FoldAll, context),
            KeyBinding::new("]", UnfoldAll, context),
            KeyBinding::new("secondary-c", CopyLines, context),
            KeyBinding::new("up", LineUp, context),
            KeyBinding::new("down", LineDown, context),
            KeyBinding::new("pageup", PageUp, context),
            KeyBinding::new("pagedown", PageDown, context),
            KeyBinding::new("home", Start, context),
            KeyBinding::new("end", End, context),
        ]);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files"));
        let subscriptions = vec![
            cx.subscribe(&desk, |this, _, event, cx| match event {
                DeskEvent::Changes => {
                    this.load_files(cx);
                    this.load_page(false, cx);
                }
                DeskEvent::File => this.follow(cx),
            }),
            cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.list(cx);
                }
            }),
        ];
        let mut this = Self {
            desk,
            files: Arc::default(),
            files_failed: None,
            rows: Rc::default(),
            filter,
            only_changed: false,
            closed_folders: HashSet::new(),
            files_scroll: UniformListScrollHandle::new(),
            path: None,
            change: None,
            shown: Shown::Nothing,
            colours: Arc::default(),
            painted: None,
            lines: Rc::default(),
            folded: HashSet::new(),
            kept: HashMap::new(),
            scroll: UniformListScrollHandle::new(),
            across: Across::default(),
            outline_scroll: UniformListScrollHandle::new(),
            picked: None,
            top: 0,
            width: 0.0,
            pane: Pane::Files,
            listing: false,
            focus: cx.focus_handle(),
            list_generation: 0,
            page_generation: 0,
            colour_generation: 0,
            _subscriptions: subscriptions,
        };
        this.load_files(cx);
        this.load_page(true, cx);
        this
    }

    fn page(&self) -> Option<&Arc<Page>> {
        match &self.shown {
            Shown::Page(page) => Some(page),
            _ => None,
        }
    }

    fn load_files(&mut self, cx: &mut Context<Self>) {
        self.list_generation += 1;
        let generation = self.list_generation;
        let desk = self.desk.read(cx);
        let Some(git) = desk.git.clone() else { return };
        let changes = desk.changes.clone();
        let found = cx.background_executor().spawn(async move {
            let files = git.files();
            let failed = files.as_ref().err().cloned();
            (Files::new(&files.unwrap_or_default(), &changes), failed)
        });
        cx.spawn(async move |this, cx| {
            let (files, failed) = found.await;
            this.update(cx, |this, cx| {
                if this.list_generation == generation {
                    this.files = Arc::new(files);
                    this.files_failed = failed.map(Into::into);
                    this.list(cx);
                    this.find_row();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Lays the file list out again after the filter, a folder or the files changed.
    fn list(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value();
        self.rows = Rc::new(self.files.rows(&query, self.only_changed, &self.closed_folders));
        cx.notify();
    }

    /// Brings the open file into sight in the list.
    fn find_row(&self) {
        let row = self.rows.iter().position(|row| match row {
            FileRow::File { path, .. } => Some(path) == self.path.as_ref(),
            FileRow::Folder { .. } => false,
        });
        if let Some(row) = row {
            self.files_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    /// The desk points at another file or line.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let desk = self.desk.read(cx);
        if desk.file != self.path || self.page().is_none() {
            return self.load_page(true, cx);
        }
        // Drops the answer for a file that was asked for in between.
        self.page_generation += 1;
        if let Some(line) = desk.line {
            self.reveal(line.saturating_sub(1), cx);
        }
    }

    /// Reads the desk's file. `go` also moves to the desk's line once it is there.
    fn load_page(&mut self, go: bool, cx: &mut Context<Self>) {
        self.page_generation += 1;
        let generation = self.page_generation;
        let desk = self.desk.read(cx);
        let (Some(git), Some(path)) = (desk.git.clone(), desk.file.clone()) else {
            self.shown = Shown::Nothing;
            self.path = None;
            return cx.notify();
        };
        let scope = if desk.source == Source::Branch { Scope::Branch } else { Scope::Uncommitted };
        let change = desk.change(&path).cloned();
        if matches!(self.shown, Shown::Nothing) {
            self.shown = Shown::Loading;
        }
        cx.notify();
        let wanted = path.clone();
        let known = change.clone();
        let found = cx.background_executor().spawn(async move { reader::open(&git, &wanted, known.as_ref(), scope) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                if this.page_generation == generation {
                    this.install(path, change, found, go, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn install(
        &mut self,
        path: String,
        change: Option<FileChange>,
        found: Result<Opened, String>,
        go: bool,
        cx: &mut Context<Self>,
    ) {
        let same = self.path.as_ref() == Some(&path);
        let was = self.page().cloned();
        if !same {
            if let (Some(old), true) = (self.path.take(), was.is_some()) {
                self.kept.insert(old, Kept { folded: std::mem::take(&mut self.folded), top: self.top });
            }
            self.picked = None;
        }
        self.path = Some(path);
        self.change = change;
        self.shown = match found {
            Ok(Opened::Page(page)) => Shown::Page(Arc::from(page)),
            Ok(Opened::Empty) => Shown::Closed("This file is empty", "There is nothing to read in it.".into()),
            Ok(Opened::Binary { bytes }) => Shown::Closed(
                "This is not a text file",
                format!("It is {} of binary data, so it has no lines to show.", size(bytes)).into(),
            ),
            Ok(Opened::Big { bytes }) => Shown::Closed(
                "This file is too large to read here",
                format!("It is {}. Files up to {} open.", size(bytes), size(reader::LIMIT)).into(),
            ),
            Err(why) => Shown::Failed(why.into()),
        };
        let Some(page) = self.page().cloned() else {
            self.colours = Arc::default();
            self.painted = None;
            self.lines = Rc::default();
            self.folded.clear();
            self.find_row();
            return cx.notify();
        };
        let mut top = None;
        if same {
            // A block that is gone cannot stay closed.
            self.folded.retain(|&start| page.fold_at(start).is_some());
        } else {
            let kept = self.kept.remove(page.path.as_str());
            self.folded = kept.as_ref().map(|kept| kept.folded.clone()).unwrap_or_default();
            self.folded.retain(|&start| page.fold_at(start).is_some());
            top = Some(kept.map_or(0, |kept| kept.top));
            self.across.go(0.0);
            self.find_row();
        }
        self.across.fit(page.widest);
        let count = page.lines.len() as u32;
        self.picked = self.picked.filter(|(a, b)| *a < count && *b < count);
        if !same || was.is_none_or(|was| was.text != page.text) {
            self.colours = Arc::default();
            self.painted = None;
        }
        self.lay_out();
        if let Some(top) = top {
            self.scroll_to(top, 0);
        }
        let line = self.desk.read(cx).line.filter(|_| go);
        if let Some(line) = line {
            self.reveal(line.saturating_sub(1), cx);
        }
        cx.notify();
    }

    /// Colours the page again if it has none, or the ones of another palette.
    fn paint(&mut self, p: Palette, cx: &mut Context<Self>) {
        if self.painted == Some(p) {
            return;
        }
        let Some(page) = self.page().cloned() else { return };
        self.painted = Some(p);
        self.colour_generation += 1;
        let generation = self.colour_generation;
        let found = cx.background_executor().spawn(async move {
            let mut colours = Colours::with_capacity(page.lines.len());
            for lines in page.chunks(PIECE) {
                let (Some(first), Some(last)) = (page.lines.get(lines.start), page.lines.get(lines.end - 1)) else {
                    continue;
                };
                let mut found = parts::colours(&page.text[first.start..last.end], &page.path, p);
                found.resize(lines.len(), Vec::new());
                colours.append(&mut found);
            }
            colours
        });
        cx.spawn(async move |this, cx| {
            let colours = found.await;
            this.update(cx, |this, cx| {
                if this.colour_generation == generation {
                    this.colours = Arc::new(colours);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Works out which lines are in sight, keeping the first one where it is.
    fn lay_out(&mut self) {
        let Some(page) = self.page() else { return };
        self.lines = Rc::new(visible(page.lines.len() as u32, &page.folds, &self.folded));
    }

    /// The row that shows a line, or the closed block that hides it.
    fn row(&self, line: u32) -> usize {
        self.lines.partition_point(|&shown| shown <= line).saturating_sub(1)
    }

    fn scroll_to(&self, line: u32, margin: usize) {
        self.scroll.scroll_to_item_strict_with_offset(self.row(line), ScrollStrategy::Top, margin);
    }

    /// Goes to a line, opening what hides it, and marks it.
    fn reveal(&mut self, line: u32, cx: &mut Context<Self>) {
        let Some(page) = self.page().cloned() else { return };
        let line = line.min((page.lines.len() as u32).saturating_sub(1));
        if uncover(line, &page.folds, &mut self.folded) {
            self.lay_out();
        }
        self.picked = Some((line, line));
        self.listing = false;
        self.scroll_to(line, MARGIN);
        cx.notify();
    }

    /// Goes to a line here and in the other tools.
    fn jump(&mut self, line: u32, cx: &mut Context<Self>) {
        self.reveal(line, cx);
        if let Some(path) = self.path.clone() {
            self.desk.update(cx, |desk, cx| desk.open(path, Some(line + 1), cx));
        }
    }

    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.listing = false;
        self.desk.update(cx, |desk, cx| desk.open(path, None, cx));
        cx.notify();
    }

    fn toggle_fold(&mut self, start: u32, cx: &mut Context<Self>) {
        let top = self.top;
        if !self.folded.remove(&start) {
            self.folded.insert(start);
        }
        self.lay_out();
        // Closing a block whose head is above the edge would otherwise move the page away.
        if start < top {
            self.scroll_to(start, 0);
        }
        cx.notify();
    }

    fn fold_all(&mut self, close: bool, cx: &mut Context<Self>) {
        let Some(page) = self.page().cloned() else { return };
        let top = self.top;
        self.folded = if close { page.folds.iter().map(|fold| fold.start).collect() } else { HashSet::new() };
        self.lay_out();
        self.scroll_to(top, 0);
        cx.notify();
    }

    /// Where the search for the next change starts: the picked line while it is in sight.
    fn anchor(&self) -> (u32, bool) {
        let rows = self.rows_in_sight();
        match self.picked {
            Some((_, line)) if rows.contains(&self.row(line)) => (line, true),
            _ => (self.top, false),
        }
    }

    /// The change before and after the anchor, and the one it stands on.
    fn stops(&self) -> (Option<usize>, Option<usize>, Option<usize>) {
        let Some(page) = self.page() else { return (None, None, None) };
        let (line, picked) = self.anchor();
        let here = page.runs.iter().position(|run| picked && page.stop(run) == line);
        if let Some(here) = here {
            return (here.checked_sub(1), Some(here + 1).filter(|ix| *ix < page.runs.len()), Some(here));
        }
        let next = page.runs.partition_point(|run| page.stop(run) < line);
        (next.checked_sub(1), Some(next).filter(|ix| *ix < page.runs.len()), None)
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let (before, after, _) = self.stops();
        let Some(ix) = (if forward { after } else { before }) else { return };
        let Some(line) = self.page().map(|page| page.stop(&page.runs[ix])) else { return };
        self.jump(line, cx);
    }

    fn pick(&mut self, line: u32, extend: bool, cx: &mut Context<Self>) {
        let first = self.picked.filter(|_| extend).map_or(line, |picked| picked.0);
        self.picked = Some((first, line));
        if !extend && let Some(path) = self.path.clone() {
            // Only tells the others: this view is already where it should be.
            self.desk.update(cx, |desk, cx| desk.open(path, Some(line + 1), cx));
        }
        cx.notify();
    }

    fn picked_lines(&self) -> Option<(u32, u32)> {
        self.picked.map(|(a, b)| (a.min(b), a.max(b)))
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let (Some(page), Some((first, last))) = (self.page(), self.picked_lines()) else { return };
        let text: Vec<&str> = (first..=last).map(|line| page.line(line)).collect();
        cx.write_to_clipboard(ClipboardItem::new_string(text.join("\n")));
    }

    fn rows_in_sight(&self) -> std::ops::Range<usize> {
        let first = self.row(self.top);
        let height = f32::from(self.scroll.0.borrow().base_handle.bounds().size.height);
        first..first + (height / self.across.line_height().max(1.0)) as usize
    }

    fn scroll_by(&mut self, rows: f32, cx: &mut Context<Self>) {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let offset = handle.offset();
        let y = (offset.y - px(rows * self.across.line_height())).clamp(-handle.max_offset().y, px(0.));
        handle.set_offset(point(offset.x, y));
        cx.notify();
    }

    /// Takes in what the last layout found: the width, and the first line in sight.
    fn measured(&mut self, width: f32, cx: &mut Context<Self>) {
        let offset = f32::from(self.scroll.0.borrow().base_handle.offset().y);
        let row = (-offset / self.across.line_height().max(1.0) + 0.05).max(0.0) as usize;
        let top = self.lines.get(row).copied().unwrap_or(0);
        if self.top == top && self.width == width {
            return;
        }
        self.top = top;
        self.width = width;
        cx.notify();
    }

    fn body(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let small = self.width < SMALL;
        let wide = self.width >= WIDE;
        let main = if small && self.listing { self.side(self.pane, false, p, cx) } else { self.reading(p, window, cx) };
        h_flex()
            .size_full()
            .items_stretch()
            .when(!small, |row| {
                let pane = if wide { Pane::Files } else { self.pane };
                row.child(
                    div()
                        .w(px(210.))
                        .flex_none()
                        .h_full()
                        .border_r_1()
                        .border_color(p.line)
                        .child(self.side(pane, !wide, p, cx)),
                )
            })
            .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(main))
            .when(wide, |row| {
                row.child(div().w(px(210.)).flex_none().h_full().border_l_1().border_color(p.line).child(self.side(
                    Pane::Outline,
                    false,
                    p,
                    cx,
                )))
            })
            .into_any_element()
    }

    /// The code with what belongs to it above, or why there is none.
    fn reading(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let body = match &self.shown {
            Shown::Nothing => {
                let small = self.width < SMALL;
                let hint = if small { "Press Files to choose one." } else { "Choose one from the list of files." };
                parts::message("No file is open", hint, p)
            }
            Shown::Loading => parts::message("Opening the file", "This takes a moment.", p),
            Shown::Failed(why) => parts::message("Could not open the file", why.clone(), p),
            Shown::Closed(title, detail) => parts::message(*title, detail.clone(), p),
            Shown::Page(page) => {
                let page = page.clone();
                self.code(&page, p, window, cx)
            }
        };
        v_flex()
            .size_full()
            .child(self.toolbar(p, cx))
            .children(self.notes().into_iter().map(|note| {
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(p.line)
                    .bg(p.raised)
                    .text_xs()
                    .text_color(p.muted)
                    .child(note)
            }))
            .child(div().flex_1().min_h_0().w_full().child(body))
            .into_any_element()
    }
}

/// "512 bytes", "3 KB", "12 MB".
fn size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        _ => format!("{} MB", bytes / 1_000_000),
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.paint(p, cx);
        let body = self.body(p, window, cx);
        let view = cx.weak_entity();
        div()
            .id("reader")
            .key_context("Reader")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &FoldAll, _, cx| this.fold_all(true, cx)))
            .on_action(cx.listener(|this, _: &UnfoldAll, _, cx| this.fold_all(false, cx)))
            .on_action(cx.listener(|this, _: &CopyLines, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll_by(-1.0, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll_by(1.0, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                this.scroll_by(2.0 - this.rows_in_sight().len() as f32, cx);
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                this.scroll_by(this.rows_in_sight().len() as f32 - 2.0, cx);
            }))
            .on_action(cx.listener(|this, _: &Start, _, cx| this.scroll_by(-1e7, cx)))
            .on_action(cx.listener(|this, _: &End, _, cx| this.scroll_by(1e7, cx)))
            // Nothing is drawn before the width is known, so the panes never jump into place.
            .when(self.width > 0.0, |root| root.child(body))
            .child(
                // Comes after the code, so it sees where this frame scrolled to.
                canvas(
                    move |bounds, _, cx| {
                        let width = f32::from(bounds.size.width);
                        let view = view.clone();
                        cx.defer(move |cx| {
                            view.update(cx, |this, cx| this.measured(width, cx)).ok();
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
    }
}
