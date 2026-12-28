//! A diff that names its noise: moved code and spacing changes step back, so what is left is
//! what has to be read.

mod draw;
mod page;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use banyan_client::change::FileChange;
use banyan_client::git::Scope;
use banyan_client::read::compare::{Analysis, Fold, Row, Shown, View, analyze, find, rows, wrap};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Entity, FocusHandle, KeyBinding, ScrollStrategy, Subscription, UniformListScrollHandle,
    Window, actions,
};

use self::page::Page;
use super::Tool;
use crate::theme::Palette;
use crate::views::desk::data::{Desk, DeskEvent, Source};

pub const TOOL: Tool = Tool {
    id: "compare",
    name: "Compare",
    line: "Reads a diff without the noise: moved code and spacing changes are named and can be folded away.",
    open,
};

actions!(compare, [NextPlace, PreviousPlace, NextFile, PreviousFile]);

/// Width of the file list.
const LIST: f32 = 232.0;
/// Below this width the list takes the place of the code instead of standing next to it.
const NARROW: f32 = 580.0;
/// From this width of the code on, old and new stand side by side unless the reader says otherwise.
const SPLIT_FROM: f32 = 860.0;
/// Below this width two columns cannot be read.
const SPLIT_MIN: f32 = 640.0;

fn open(desk: Entity<Desk>, _: &mut Window, cx: &mut App) -> AnyView {
    let context = Some("Compare && !Input");
    cx.bind_keys([
        KeyBinding::new("j", NextPlace, context),
        KeyBinding::new("k", PreviousPlace, context),
        KeyBinding::new("n", NextFile, context),
        KeyBinding::new("p", PreviousFile, context),
    ]);
    cx.new(|cx| Compare::new(desk, cx)).into()
}

/// A change and everything found out about it.
struct Work {
    files: Arc<Vec<FileChange>>,
    found: Analysis,
    /// Files by lines left to read.
    order: Vec<usize>,
}

/// Where to go once a file is ready to show.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Goal {
    Top,
    /// The first or the last place to read.
    First,
    Last,
    Line {
        old: bool,
        number: u32,
    },
}

/// The rows of the open file at the current width.
#[derive(Default)]
struct Layout {
    rows: Vec<Row>,
    /// A row and which piece of its wrapped lines.
    lines: Vec<(usize, usize)>,
    wraps: HashMap<(usize, usize), Vec<Range<usize>>>,
}

struct Compare {
    desk: Entity<Desk>,
    work: Option<Arc<Work>>,
    file: Option<usize>,
    page: Option<Arc<Page>>,
    layout: Layout,
    hide_moved: bool,
    hide_spacing: bool,
    /// What the reader picked, over what fits.
    split: Option<bool>,
    /// The file list is hidden where there is room for it, or shown where there is not.
    list: bool,
    opened: HashSet<Fold>,
    goal: Option<Goal>,
    /// The palette the page was coloured for.
    painted: Option<Palette>,
    /// The line pointed at, as (old, number).
    aim: Option<(bool, u32)>,
    /// The row last stepped to.
    at: Option<usize>,
    width: f32,
    /// Width of one character of code.
    cell: f32,
    generation: u64,
    page_generation: u64,
    scroll: UniformListScrollHandle,
    list_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Compare {
    fn new(desk: Entity<Desk>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&desk, |this, _, event, cx| match event {
            DeskEvent::Changes => this.analyze(cx),
            DeskEvent::File => this.follow(true, cx),
        })];
        let mut this = Self {
            desk,
            work: None,
            file: None,
            page: None,
            layout: Layout::default(),
            hide_moved: false,
            hide_spacing: true,
            split: None,
            list: false,
            opened: HashSet::new(),
            goal: None,
            painted: None,
            aim: None,
            at: None,
            width: 0.0,
            cell: 7.5,
            generation: 0,
            page_generation: 0,
            scroll: UniformListScrollHandle::new(),
            list_scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.analyze(cx);
        this
    }

    fn narrow(&self) -> bool {
        self.width < NARROW
    }

    /// Whether the file list stands next to the code.
    fn list_beside(&self) -> bool {
        !self.narrow() && !self.list
    }

    fn code_width(&self) -> f32 {
        self.width - if self.list_beside() { LIST } else { 0.0 }
    }

    fn can_split(&self) -> bool {
        self.code_width() >= SPLIT_MIN
    }

    fn split(&self) -> bool {
        self.can_split() && self.split.unwrap_or(self.code_width() >= SPLIT_FROM)
    }

    fn change(&self) -> Option<&FileChange> {
        self.work.as_ref()?.files.get(self.file?)
    }

    fn analyze(&mut self, cx: &mut Context<Self>) {
        let files = self.desk.read(cx).changes.clone();
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let work = cx
                .background_executor()
                .spawn(async move {
                    let found = analyze(&files);
                    let order = found.order(&files);
                    Work { files, found, order }
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                // The same change again must not lose the place or the opened folds.
                let same = this.work.as_ref().is_some_and(|known| known.files == work.files);
                let path = this.change().map(|change| change.path.clone());
                this.work = Some(Arc::new(work));
                let next = this.desk.read(cx).file.clone();
                if same && path == next && this.page.is_some() {
                    return this.prepare(cx);
                }
                let first = this.file.is_none();
                this.file = None;
                this.follow(first, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows the desk's open file. `pointed` when the desk's line was just picked.
    fn follow(&mut self, pointed: bool, cx: &mut Context<Self>) {
        let Some(work) = self.work.clone() else { return };
        let desk = self.desk.read(cx);
        let line = desk.line.filter(|_| pointed);
        let file = desk.file.as_ref().and_then(|path| work.files.iter().position(|file| file.path == *path));
        if self.goal.is_none() {
            self.goal = line.map(|number| Goal::Line { old: false, number });
        }
        if file.is_some() && file == self.file && self.page.is_some() {
            return self.reach(cx);
        }
        self.goal.get_or_insert(Goal::Top);
        self.file = file;
        self.page = None;
        self.layout = Layout::default();
        self.opened.clear();
        self.at = None;
        self.aim = None;
        self.prepare(cx);
        cx.notify();
    }

    /// Reads and colours the open file.
    fn prepare(&mut self, cx: &mut Context<Self>) {
        let (Some(work), Some(file)) = (self.work.clone(), self.file) else { return };
        self.page_generation += 1;
        let generation = self.page_generation;
        let p = Palette::of(cx);
        self.painted = Some(p);
        let desk = self.desk.read(cx);
        let git = desk.git.clone();
        let scope = match desk.source {
            Source::Branch => Scope::Branch,
            Source::Uncommitted | Source::Session => Scope::Uncommitted,
        };
        cx.spawn(async move |this, cx| {
            let page =
                cx.background_executor().spawn(async move { Page::read(&work, file, git.as_ref(), scope, p) }).await;
            this.update(cx, |this, cx| {
                if this.page_generation != generation {
                    return;
                }
                this.page = Some(Arc::new(page));
                this.lay();
                this.reach(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Works out the rows again after the file, the width or a switch changed.
    fn lay(&mut self) {
        let (Some(work), Some(file), Some(page)) = (&self.work, self.file, &self.page) else { return };
        let Some(change) = work.files.get(file) else { return };
        let view = View { split: self.split(), hide_moved: self.hide_moved, hide_spacing: self.hide_spacing };
        let rows = rows(change, &work.found, file, view, &self.opened);
        let columns = self.columns(page.digits);
        let mut layout = Layout::default();
        let empty = Shown::of("");
        for (ix, row) in rows.iter().enumerate() {
            let mut pieces = |hunk: usize, line: usize| {
                let shown = page.line(hunk, line).map_or(&empty, |line| &line.shown);
                if shown.text.len() <= columns {
                    return 1;
                }
                let pieces = wrap(&shown.text, columns);
                let count = pieces.len();
                if count > 1 {
                    layout.wraps.insert((hunk, line), pieces);
                }
                count
            };
            let count = match *row {
                Row::Hunk(_) | Row::Head { .. } => 1,
                Row::One { hunk, line } => pieces(hunk, line),
                Row::Two { hunk, old, new } => {
                    let old = old.map_or(1, |line| pieces(hunk, line));
                    old.max(new.map_or(1, |line| pieces(hunk, line)))
                }
            };
            layout.lines.extend((0..count).map(|piece| (ix, piece)));
        }
        layout.rows = rows;
        self.layout = layout;
    }

    /// Goes where the last request wanted to be, now that the rows are there.
    fn reach(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(goal) = self.goal.take() else { return };
        let row = match goal {
            Goal::Top => {
                return self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
            }
            Goal::First => self.places().first().copied(),
            Goal::Last => self.places().last().copied(),
            Goal::Line { old, number } => {
                self.aim = Some((old, number));
                self.uncover(old, number)
            }
        };
        let Some(row) = row else { return };
        self.at = Some(row);
        self.show_row(row);
    }

    /// The row of a line. Opens the fold it is hidden in.
    fn uncover(&mut self, old: bool, number: u32) -> Option<usize> {
        let row = find(self.change()?, &self.layout.rows, old, number)?;
        let Some(Row::Head { fold, open: Some(false), .. }) = self.layout.rows.get(row).copied() else {
            return Some(row);
        };
        self.opened.insert(fold);
        self.lay();
        find(self.change()?, &self.layout.rows, old, number)
    }

    fn show_row(&mut self, row: usize) {
        let line = self.layout.lines.partition_point(|line| line.0 < row);
        self.scroll.scroll_to_item_strict(line, ScrollStrategy::Center);
    }

    /// The first row of every piece that has to be read.
    fn places(&self) -> Vec<usize> {
        let (Some(work), Some(file)) = (&self.work, self.file) else { return Vec::new() };
        let edit = |row: &Row| draw::edited(&work.found, file, row);
        let rows = &self.layout.rows;
        (0..rows.len()).filter(|&ix| edit(&rows[ix]) && !(ix > 0 && edit(&rows[ix - 1]))).collect()
    }

    /// Goes to the next or the previous place to read, into the next file when this one is done.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let places = self.places();
        let next = match (self.at, down) {
            (None, true) => places.first(),
            (None, false) => None,
            (Some(at), true) => places.iter().find(|&&row| row > at),
            (Some(at), false) => places.iter().rev().find(|&&row| row < at),
        };
        if let Some(&row) = next {
            self.at = Some(row);
            self.show_row(row);
            return cx.notify();
        }
        self.step_file(down, if down { Goal::First } else { Goal::Last }, cx);
    }

    /// Opens the next or the previous file that has something left to read.
    fn step_file(&mut self, down: bool, goal: Goal, cx: &mut Context<Self>) {
        let Some(work) = self.work.clone() else { return };
        let open: Vec<usize> = work.order.iter().copied().filter(|&ix| work.found.files[ix].read > 0).collect();
        let at = open.iter().position(|&ix| Some(ix) == self.file);
        let next = match (at, down) {
            (Some(at), true) => open.get(at + 1),
            (Some(at), false) => at.checked_sub(1).and_then(|at| open.get(at)),
            (None, true) => open.first(),
            (None, false) => open.last(),
        };
        if let Some(&next) = next {
            self.open_file(next, goal, cx);
        }
    }

    fn open_file(&mut self, file: usize, goal: Goal, cx: &mut Context<Self>) {
        let Some(path) = self.work.as_ref().and_then(|work| work.files.get(file)).map(|file| file.path.clone()) else {
            return;
        };
        if self.narrow() {
            self.list = false;
        }
        cx.notify();
        self.goal = Some(goal);
        if self.file == Some(file) {
            if self.page.is_some() {
                self.reach(cx);
            }
            return;
        }
        self.desk.update(cx, |desk, cx| desk.open(path, None, cx));
    }

    fn toggle_fold(&mut self, fold: Fold, cx: &mut Context<Self>) {
        if !self.opened.remove(&fold) {
            self.opened.insert(fold);
        }
        self.relay(cx);
    }

    /// The line at the top of the view.
    fn top(&self) -> usize {
        let scroll = self.scroll.0.borrow();
        let Some(size) = scroll.last_item_size else { return 0 };
        let whole = f32::from(size.contents.height);
        if whole <= 0.0 {
            return 0;
        }
        (-f32::from(scroll.base_handle.offset().y) / whole * self.layout.lines.len() as f32).round().max(0.0) as usize
    }

    /// Lays out again and keeps the row at the top in place.
    fn relay(&mut self, cx: &mut Context<Self>) {
        let top = self.top();
        let anchor = self.layout.lines.get(top..).and_then(|lines| {
            lines.iter().find_map(|line| match *self.layout.rows.get(line.0)? {
                Row::One { hunk, line } => Some((hunk, line)),
                Row::Two { hunk, old, new } => Some((hunk, new.or(old)?)),
                Row::Head { fold, .. } => Some(fold),
                Row::Hunk(_) => None,
            })
        });
        self.lay();
        self.at = None;
        cx.notify();
        let Some(anchor) = anchor.filter(|_| top > 0) else { return };
        let holds = |row: &Row| match row {
            Row::One { hunk, line } => (*hunk, *line) >= anchor,
            Row::Two { hunk, old, new } => (*hunk, old.unwrap_or(0).max(new.unwrap_or(0))) >= anchor,
            Row::Head { fold, .. } => *fold >= anchor,
            Row::Hunk(_) => false,
        };
        if let Some(line) = self.layout.lines.iter().position(|line| holds(&self.layout.rows[line.0])) {
            self.scroll.scroll_to_item_strict(line, ScrollStrategy::Top);
        }
    }

    fn measured(&mut self, width: f32, cell: f32, cx: &mut Context<Self>) {
        if (self.width - width).abs() < 0.5 && (self.cell - cell).abs() < 0.01 {
            return;
        }
        let was_narrow = self.narrow();
        (self.width, self.cell) = (width, cell);
        if self.narrow() != was_narrow {
            self.list = false;
        }
        self.relay(cx);
    }
}
