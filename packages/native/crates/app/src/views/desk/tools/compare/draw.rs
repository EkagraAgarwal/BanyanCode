//! How the comparison looks.

use std::ops::Range;

use banyan_client::change::{ChangeLine, LineKind};
use banyan_client::read::compare::{Analysis, At, Class, Count, Fold, Row, What};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Hsla, SharedString, Window, canvas, div, font, px, uniform_list};

use super::{Compare, Goal, LIST, NextFile, NextPlace, PreviousFile, PreviousPlace, Work};
use crate::theme::Palette;
use crate::views::desk::parts;

/// The coloured edge, the `+` column and the space at the end of a line of code.
const EDGE: f32 = 3.0;
const MARK: f32 = 16.0;
const END: f32 = 14.0;
/// Below this width of the code only one column of line numbers fits.
const ONE_NUMBER: f32 = 440.0;

/// Whether a row has a line that has to be read.
pub(super) fn edited(found: &Analysis, file: usize, row: &Row) -> bool {
    let edit = |hunk: usize, line: usize| found.at(At { file, hunk, line }).class == Class::Edit;
    match *row {
        Row::One { hunk, line } => edit(hunk, line),
        Row::Two { hunk, old, new } => old.into_iter().chain(new).any(|line| edit(hunk, line)),
        Row::Hunk(_) | Row::Head { .. } => false,
    }
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// What the list says about a file without anything left to read.
fn nothing_left(count: &Count, binary: bool) -> &'static str {
    match (count.moved > 0, count.spacing > 0) {
        _ if binary => "binary",
        (true, true) => "moved, spacing",
        (true, false) => "only moved",
        (false, true) => "only spacing",
        (false, false) => "no lines",
    }
}

impl Compare {
    fn number_width(&self, digits: usize) -> f32 {
        (digits.max(2) as f32 * self.cell + 10.0).ceil()
    }

    fn numbers(&self) -> usize {
        if self.split() || self.code_width() < ONE_NUMBER { 1 } else { 2 }
    }

    /// Characters of code that fit in one row.
    pub(super) fn columns(&self, digits: usize) -> usize {
        let width = if self.split() { self.code_width() / 2.0 - 1.0 } else { self.code_width() };
        let taken = EDGE + MARK + END + self.numbers() as f32 * self.number_width(digits);
        ((width - taken) / self.cell).floor().max(8.0) as usize
    }

    /// The whole change in one line, and the switches.
    fn head(&self, work: &Work, p: Palette, cx: &mut Context<Self>) -> Div {
        let total = work.found.total;
        let left = work.found.files.iter().filter(|count| count.read > 0).count();
        let files = parts::plural(work.files.len(), "file");
        let sentence = if total.changed == 0 {
            format!("{files}, no changed lines")
        } else {
            format!("{files}: {}", total.sentence())
        };
        let done = work.files.len() - left;
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_4()
            .gap_y_1()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(p.line)
            .child(div().id("compare-total").min_w_0().text_sm().child(SharedString::from(sentence)).when(
                done > 0,
                |line| {
                    let text = format!("{} with nothing left to read", parts::plural(done, "file"));
                    line.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
                },
            ))
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_1()
                    .text_sm()
                    .child(
                        Switch::new("compare-moved")
                            .small()
                            .checked(self.hide_moved)
                            .label("Hide moved code")
                            .on_click(cx.listener(|this, &on, _, cx| {
                                this.hide_moved = on;
                                this.opened.clear();
                                this.relay(cx);
                            })),
                    )
                    .child(
                        Switch::new("compare-spacing")
                            .small()
                            .checked(self.hide_spacing)
                            .label("Hide spacing changes")
                            .on_click(cx.listener(|this, &on, _, cx| {
                                this.hide_spacing = on;
                                this.opened.clear();
                                this.relay(cx);
                            })),
                    ),
            )
    }

    fn file_list(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let count = self.work.as_ref().map_or(0, |work| work.order.len());
        v_flex()
            .size_full()
            .child(div().flex_none().px_2().py_1().text_xs().text_color(p.faint).child("Most left to read first"))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "compare-files",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                range.map(|ix| this.file_row(ix, p, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.list_scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.list_scroll),
            )
    }

    fn file_row(&self, at: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = self.work.as_ref().and_then(|work| {
            let ix = *work.order.get(at)?;
            Some((ix, work.files.get(ix)?, work.found.files.get(ix)?))
        });
        let Some((ix, file, count)) = row else { return div().into_any_element() };
        let done = count.read == 0 && !file.binary;
        let label = if count.read > 0 { count.read.to_string() } else { nothing_left(count, file.binary).to_owned() };
        let said = match count.read {
            0 => format!("{}, {}", file.path, label),
            read => format!("{}, {} to read", file.path, parts::plural(read, "line")),
        };
        let tip = format!("{}\n{}", file.path, if file.binary { "Binary file".into() } else { count.sentence() });
        h_flex()
            .id(SharedString::from(format!("compare-{}", file.path)))
            .role(gpui_kit::Role::Button)
            .aria_label(SharedString::from(said))
            .h(px(26.))
            .w_full()
            .gap_2()
            .px_2()
            .text_sm()
            .cursor_pointer()
            .when(Some(ix) == self.file, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.raised))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.open_file(ix, Goal::Top, cx)))
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .text_xs()
                    .text_color(if done { p.faint } else { parts::status_color(file.status, p) })
                    .child(file.status.letter()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if done { p.faint } else { p.text })
                    .child(SharedString::from(name(&file.path).to_owned())),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(if count.read > 0 { p.muted } else { p.faint })
                    .child(SharedString::from(label)),
            )
            .into_any_element()
    }

    /// The open file, what is left of it, and the ways through it.
    fn file_bar(&self, work: &Work, p: Palette, cx: &mut Context<Self>) -> Div {
        let narrow = self.narrow();
        let beside = self.list_beside();
        let file = self.file.and_then(|ix| Some((work.files.get(ix)?, work.found.files.get(ix)?)));
        let split = self.split();
        let title = match file {
            Some((file, count)) => {
                let path = match &file.old_path {
                    Some(old) if *old != file.path => format!("{old} → {}", file.path),
                    _ => file.path.clone(),
                };
                let sentence = if file.binary { "Binary file".to_owned() } else { count.sentence() };
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(SharedString::from(path)))
                    .child(div().text_xs().text_color(p.muted).child(SharedString::from(sentence)))
            }
            None => v_flex().flex_1(),
        };
        h_flex()
            .flex_none()
            .gap_1()
            .pl_2()
            .pr_2()
            .py_1()
            .border_b_1()
            .border_color(p.line)
            .child(
                Button::new("compare-list")
                    .ghost()
                    .xsmall()
                    .icon(IconName::PanelLeft)
                    .selected(beside || (narrow && self.list))
                    .tooltip(if beside || (narrow && self.list) { "Hide the files" } else { "Show the files" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.list = !this.list;
                        this.relay(cx);
                    })),
            )
            .child(title)
            .child(
                Button::new("compare-previous")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ArrowUp)
                    .tooltip("Previous place to read (k)")
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            )
            .child(
                Button::new("compare-next")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ArrowDown)
                    .tooltip("Next place to read (j). Goes on to the next file.")
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            )
            .when(!narrow, |bar| {
                bar.child(
                    Button::new("compare-split")
                        .ghost()
                        .xsmall()
                        .label("Side by side")
                        .selected(split)
                        .disabled(!self.can_split())
                        .tooltip(if self.can_split() {
                            "Show the old and the new lines next to each other"
                        } else {
                            "Needs more room. Hide the files or the chat."
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.split = Some(!split);
                            this.relay(cx);
                        })),
                )
            })
    }

    fn body(&self, work: &Work, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if work.files.is_empty() {
            return parts::message("Nothing changed here", "Pick another source above, or make a change first.", p);
        }
        let Some(change) = self.change() else {
            let detail = match &self.desk.read(cx).file {
                Some(path) => format!("{path} has no changes in this source. Pick a file from the list."),
                None => "Pick a file from the list.".into(),
            };
            return parts::message("No comparison for this file", detail, p);
        };
        if change.binary {
            return parts::message("A binary file", "Its content cannot be compared as lines.", p);
        }
        if change.hunks.is_empty() {
            let detail = match &change.old_path {
                Some(old) => format!("It was renamed from {old} and its lines stayed the same."),
                None => "Only its name, mode or existence changed.".into(),
            };
            return parts::message("No lines changed", detail, p);
        }
        if self.page.is_none() {
            return parts::message("Comparing", "", p);
        }
        let split = self.split();
        div()
            .relative()
            .size_full()
            .child(
                uniform_list(
                    "compare-lines",
                    self.layout.lines.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range.map(|ix| this.row(ix, p, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            // One line through every row, so the halves read as two columns.
            .when(split, |body| {
                body.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px((self.code_width() / 2.0).floor()))
                        .w(px(1.))
                        .bg(p.line),
                )
            })
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }

    fn row(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let height = px(parts::line_height(cx));
        let base = h_flex().h(height).w_full().overflow_hidden();
        let Some(&(at, piece)) = self.layout.lines.get(ix) else { return base.into_any_element() };
        let Some(row) = self.layout.rows.get(at) else { return base.into_any_element() };
        let here = self.at == Some(at) && piece == 0;
        match *row {
            Row::Hunk(hunk) => base.child(self.hunk_row(hunk, p)).into_any_element(),
            Row::Head { what, lines, fold, open } => self.fold_row(what, lines, fold, open, p, cx),
            Row::One { hunk, line } => base.child(self.code(hunk, line, piece, here, p, cx)).into_any_element(),
            Row::Two { hunk, old, new } => {
                let half = |line: Option<usize>, left: bool, cx: &mut Context<Self>| {
                    let width = (self.code_width() / 2.0).floor();
                    let width = if left { width } else { self.code_width() - width };
                    let half = div().w(px(width)).flex_none().h_full().overflow_hidden();
                    match line {
                        Some(line) => half.child(self.code_side(hunk, line, left, piece, here, p, cx)),
                        None => half.bg(p.raised),
                    }
                };
                let (old, new) = (half(old, true, cx), half(new, false, cx));
                base.child(old).child(new).into_any_element()
            }
        }
    }

    fn hunk_row(&self, hunk: usize, p: Palette) -> Div {
        let (start, section) = self
            .change()
            .and_then(|change| change.hunks.get(hunk))
            .map_or((0, ""), |hunk| (hunk.new_start.max(1), hunk.section.as_str()));
        h_flex()
            .size_full()
            .px_2()
            .gap_2()
            .bg(p.raised)
            .text_xs()
            .child(div().flex_none().text_color(p.faint).child(format!("Line {start}")))
            .child(div().min_w_0().truncate().text_color(p.muted).child(SharedString::from(section.to_owned())))
    }

    /// Names moved code or spacing changes. Opens and closes them when they are hidden.
    fn fold_row(
        &self,
        what: What,
        lines: usize,
        fold: Fold,
        open: Option<bool>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let block = |ix: usize| self.work.as_ref().and_then(|work| work.found.blocks.get(ix).copied());
        let (text, target, tone) = match what {
            What::Spacing => (format!("{}, only spacing changed", parts::plural(lines, "line")), None, p.line_strong),
            What::Gone(ix) => {
                let target = block(ix).map(|block| (block.to.file, false, block.to.start));
                (
                    if open.is_some() {
                        format!("{} moved to", parts::plural(lines, "line"))
                    } else {
                        "Moved to".into()
                    },
                    target,
                    p.sky,
                )
            }
            What::Came(ix) => {
                let target = block(ix).map(|block| (block.from.file, true, block.from.start));
                (
                    if open.is_some() {
                        format!("{} moved from", parts::plural(lines, "line"))
                    } else {
                        "Moved from".into()
                    },
                    target,
                    p.sky,
                )
            }
        };
        let path = target.and_then(|target| Some(self.work.as_ref()?.files.get(target.0)?.path.clone()));
        let edits = match what {
            What::Gone(ix) | What::Came(ix) => block(ix).map_or(0, |block| block.edited),
            What::Spacing => 0,
        };
        let row = h_flex()
            .id(("compare-fold", fold.0 * 1_000_000 + fold.1))
            .h(px(parts::line_height(cx)))
            .w_full()
            .overflow_hidden()
            .gap_1()
            .pr_2()
            .border_l(px(EDGE))
            .border_color(tone)
            .bg(p.raised)
            .text_xs()
            .text_color(p.muted)
            .child(h_flex().w(px(18.)).flex_none().justify_center().when_some(open, |slot, open| {
                let icon = if open { IconName::ChevronDown } else { IconName::ChevronRight };
                slot.child(Icon::new(icon).size(px(12.)))
            }))
            .child(div().flex_none().child(SharedString::from(text.clone())))
            .when_some(target.zip(path.clone()), |row, ((file, old, number), path)| {
                let shown = if self.code_width() < ONE_NUMBER { name(&path).to_owned() } else { path.clone() };
                let place = SharedString::from(format!("{shown}:{number}"));
                let tip = format!("Go to {path}:{number}");
                row.child(
                    div()
                        .id("place")
                        .role(gpui_kit::Role::Button)
                        .aria_label(SharedString::from(tip.clone()))
                        .min_w_0()
                        .truncate()
                        .text_color(p.sky)
                        .cursor_pointer()
                        .hover(|link| link.underline())
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_file(file, Goal::Line { old, number }, cx);
                        }))
                        .child(place),
                )
            })
            .when(edits > 0, |row| {
                let text = format!("{} edited on the way", parts::plural(edits, "line"));
                row.child(div().flex_none().text_color(p.amber).child(SharedString::from(text)))
            });
        let Some(open) = open else { return row.into_any_element() };
        row.role(gpui_kit::Role::Button)
            .aria_label(SharedString::from(format!(
                "{} {text} {}",
                if open { "Close" } else { "Open" },
                path.unwrap_or_default()
            )))
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(fold, cx)))
            .into_any_element()
    }

    fn code(&self, hunk: usize, line: usize, piece: usize, here: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let old = self.source(hunk, line).is_some_and(|line| line.kind == LineKind::Removed);
        self.code_side(hunk, line, old, piece, here, p, cx)
    }

    fn source(&self, hunk: usize, line: usize) -> Option<&ChangeLine> {
        self.change()?.hunks.get(hunk)?.lines.get(line)
    }

    /// One line of code, or one piece of it when it is wrapped.
    #[allow(clippy::too_many_arguments, reason = "everything a line can differ in")]
    fn code_side(
        &self,
        hunk: usize,
        ix: usize,
        old: bool,
        piece: usize,
        here: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let found = (self.work.as_ref(), self.file, self.page.as_ref(), self.source(hunk, ix));
        let (Some(work), Some(file), Some(page), Some(line)) = found else { return div() };
        let reading = work.found.at(At { file, hunk, line: ix });
        let Some(drawn) = page.line(hunk, ix) else { return div() };
        let (own, tone) = if line.kind == LineKind::Removed { (p.removed, p.coral) } else { (p.added, p.leaf) };
        let clear = Hsla { a: 0.0, ..p.bg };
        let (background, edge, tone) = match reading.class {
            Class::Context => (clear, clear, p.faint),
            Class::Edit => (own, if reading.block.is_some() { p.sky } else { clear }, tone),
            Class::Moved => (p.sky.opacity(0.07), p.sky, p.sky),
            // An empty line inside new code looks like the code around it.
            Class::Spacing if reading.pair.is_none() => {
                (own, if reading.block.is_some() { p.sky } else { clear }, tone)
            }
            Class::Spacing => (p.raised, p.line_strong, p.muted),
        };
        let edge = if here { p.lime } else { edge };
        let mark = if reading.class == Class::Edit { tone.opacity(0.3) } else { p.muted.opacity(0.3) };
        let marker = match line.kind {
            LineKind::Added => "+",
            LineKind::Removed => "−",
            LineKind::Context => "",
        };
        let pieces = self.layout.wraps.get(&(hunk, ix));
        let whole = 0..drawn.shown.text.len();
        let range = match pieces {
            Some(pieces) => pieces.get(piece).cloned(),
            None => (piece == 0).then_some(whole),
        };
        let first = piece == 0;
        let last = pieces.map_or(1, Vec::len) == piece + 1;
        let aimed = self.aim.is_some_and(|(old, number)| (if old { line.old } else { line.new }) == Some(number));
        let number = |value: Option<u32>| {
            div()
                .w(px(self.number_width(page.digits)))
                .flex_none()
                .pr(px(6.))
                .text_right()
                .when(aimed, |cell| cell.bg(p.lifted))
                .text_color(if aimed { p.text } else { p.faint })
                .child(SharedString::from(value.filter(|_| first).map(|value| value.to_string()).unwrap_or_default()))
        };
        let inside = |ranges: &Range<usize>, range: &Range<usize>| {
            let (from, to) = (ranges.start.max(range.start), ranges.end.min(range.end));
            (from < to).then(|| from - range.start..to - range.start)
        };
        parts::code_font(cx)
            .flex()
            .items_center()
            .size_full()
            .overflow_hidden()
            .bg(background)
            .border_l(px(EDGE))
            .border_color(edge)
            .map(|row| match self.numbers() {
                2 => row.child(number(line.old)).child(number(line.new)),
                _ => row.child(number(if old { line.old } else { line.new.or(line.old) })),
            })
            .child(div().w(px(MARK)).flex_none().text_center().text_color(tone).child(if first { marker } else { "" }))
            .when_some(range, |row, range| {
                let text = drawn.shown.text.get(range.clone()).unwrap_or_default();
                let colours: Vec<_> =
                    drawn.colours.iter().filter_map(|(at, tone)| Some((inside(at, &range)?, *tone))).collect();
                let words: Vec<_> = drawn.words.iter().filter_map(|at| inside(at, &range)).collect();
                row.child(div().flex_none().child(parts::code(text, &colours, &words, mark))).when(
                    last && drawn.shown.cut > 0,
                    |row| {
                        let text = format!(" {} more characters", drawn.shown.cut);
                        row.child(div().flex_none().text_color(p.amber).child(SharedString::from(text)))
                    },
                )
            })
    }
}

impl Render for Compare {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some(work) = self.work.clone() else {
            return parts::message("Comparing the changes", "", p);
        };
        if self.page.is_some() && self.painted != Some(p) {
            self.prepare(cx);
        }
        let view = cx.weak_entity();
        let beside = self.list_beside() && !work.files.is_empty();
        let instead = self.narrow() && self.list;
        let body = if instead { self.file_list(p, cx).into_any_element() } else { self.body(&work, p, cx) };
        v_flex()
            .size_full()
            .relative()
            .key_context("Compare")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextPlace, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousPlace, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &NextFile, _, cx| this.step_file(true, Goal::Top, cx)))
            .on_action(cx.listener(|this, _: &PreviousFile, _, cx| this.step_file(false, Goal::Top, cx)))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let theme = gpui_kit::component::Theme::global(cx);
                        let (family, size) = (theme.mono_font_family.clone(), theme.mono_font_size);
                        let text = window.text_system();
                        let cell = text.ch_advance(text.resolve_font(&font(family)), size);
                        let cell = cell.map_or(f32::from(size) * 0.6, f32::from);
                        let width = f32::from(bounds.size.width);
                        cx.defer(move |cx| {
                            view.update(cx, |view, cx| view.measured(width, cell, cx)).ok();
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(self.head(&work, p, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_start()
                    .when(beside, |row| {
                        row.child(
                            div()
                                .w(px(LIST))
                                .h_full()
                                .flex_none()
                                .border_r_1()
                                .border_color(p.line)
                                .child(self.file_list(p, cx)),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(!work.files.is_empty(), |pane| pane.child(self.file_bar(&work, p, cx)))
                            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body)),
                    ),
            )
            .into_any_element()
    }
}
