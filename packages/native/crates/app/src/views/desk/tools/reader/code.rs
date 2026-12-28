//! The code itself: gutter, folds, long lines, and the bars above it.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use banyan_client::change::FileStatus;
use banyan_client::read::reader::{Mark, Page, Run, Side, columns, slice};
use gpui_kit::base::ScrollbarHandle;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable, Theme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Context, Font, Pixels, Point, Role, ScrollEvent, SharedString, Size, Window,
    div, point, px, size, uniform_list,
};

use super::{Pane, Reader, SMALL, WIDE, enclosing};
use crate::theme::Palette;
use crate::views::desk::parts;

/// Lines longer than this are drawn only where they are in sight.
const LONG: usize = 400;
const MARK: f32 = 10.0;
const ARROW: f32 = 18.0;
/// Old lines shown when the pointer rests on a mark.
const OLD: usize = 14;

/// How far the code is moved to the left. The gutter stays, so the list itself cannot do this.
#[derive(Clone, Default)]
pub(super) struct Across(Rc<Measure>);

#[derive(Default)]
struct Measure {
    x: Cell<f32>,
    widest: Cell<usize>,
    letter: Cell<f32>,
    line: Cell<f32>,
    view: Cell<Bounds<Pixels>>,
}

impl Across {
    pub(super) fn line_height(&self) -> f32 {
        self.0.line.get()
    }

    pub(super) fn fit(&self, widest: usize) {
        self.0.widest.set(widest);
    }

    fn width(&self) -> f32 {
        // Room after the last letter, for the mark of a closed block.
        self.0.widest.get() as f32 * self.0.letter.get() + 24.0
    }

    /// Returns whether anything moved.
    pub(super) fn go(&self, x: f32) -> bool {
        let most = (self.width() - f32::from(self.0.view.get().size.width)).max(0.0);
        let x = x.clamp(0.0, most);
        self.0.x.replace(x) != x
    }
}

impl ScrollbarHandle for Across {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.view.get()
    }

    fn offset(&self) -> Point<Pixels> {
        point(px(-self.0.x.get()), px(0.))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.go(-f32::from(offset.x));
    }

    fn content_size(&self) -> Size<Pixels> {
        size(px(self.width()), self.0.view.get().size.height)
    }
}

/// Sizes every line shares.
#[derive(Clone, Copy)]
struct Grid {
    letter: f32,
    line: f32,
    number: f32,
    x: f32,
    width: f32,
}

impl Reader {
    fn grid(&self, page: &Page, window: &Window, cx: &App) -> Grid {
        let theme = Theme::global(cx);
        let font = Font { family: theme.mono_font_family.clone(), ..window.text_style().font() };
        let system = window.text_system();
        let letter = system
            .ch_advance(system.resolve_font(&font), theme.mono_font_size)
            .map_or(f32::from(theme.mono_font_size) * 0.6, f32::from);
        let line = parts::line_height(cx);
        let digits = page.lines.len().max(10).ilog10() + 1;
        let number = digits as f32 * letter + 8.0;
        let gutter = MARK + number + ARROW;
        let mut view = self.scroll.0.borrow().base_handle.bounds();
        view.origin.x += px(gutter);
        view.size.width = (view.size.width - px(gutter)).max(px(0.));
        let measure = &self.across.0;
        measure.letter.set(letter);
        measure.line.set(line);
        measure.view.set(view);
        // The first frame does not know its width yet, and a narrow guess would show half a line.
        let width = if view.size.width > px(0.) { f32::from(view.size.width) } else { self.width };
        self.across.go(measure.x.get());
        Grid { letter, line, number, x: measure.x.get(), width }
    }

    pub(super) fn code(
        &mut self,
        page: &Arc<Page>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let grid = self.grid(page, window, cx);
        let gutter = MARK + grid.number + ARROW;
        let lines = self.lines.clone();
        let count = lines.len();
        let shown = page.clone();
        v_flex()
            .size_full()
            .child(self.place_bar(page, grid, p, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        uniform_list(
                            "reader-code",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                range
                                    .filter_map(|at| lines.get(at))
                                    .map(|&line| this.line_row(&shown, line, grid, p, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .restrict_scroll_to_axis()
                        .size_full(),
                    )
                    .child(
                        // Lies on top, so that it hears a sideways wheel before the list does.
                        div()
                            .id("reader-across")
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .left(px(gutter))
                            .on_scroll(cx.listener(Self::on_wheel))
                            .horizontal_scrollbar(&self.across),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
            .into_any_element()
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(self.across.line_height()));
        let sideways = event.modifiers.shift && delta.x == px(0.);
        let (along, across) = if sideways { (px(0.), delta.y) } else { (delta.y, delta.x) };
        if across.abs() <= along.abs() {
            return;
        }
        cx.stop_propagation();
        if self.across.go(self.across.0.x.get() - f32::from(across)) {
            cx.notify();
        }
    }

    /// Names what the first line in sight belongs to.
    fn place_bar(&self, page: &Page, grid: Grid, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let around = enclosing(&page.symbols, self.top);
        let last = around.len().saturating_sub(1);
        let names = around.iter().enumerate().filter_map(|(ix, &symbol)| {
            let symbol = page.symbols.get(symbol)?;
            let line = symbol.line;
            let name = div()
                .id(("reader-place", ix))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Go to {}", symbol.name)))
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .text_color(if ix == last { p.text } else { p.muted })
                .when(ix != last, |name| name.max_w(px(180.)))
                .hover(|name| name.text_color(p.lime))
                .on_click(cx.listener(move |this, _, _, cx| this.jump(line, cx)))
                .child(SharedString::from(symbol.name.clone()));
            let gap = (ix > 0).then(|| div().flex_none().text_color(p.faint).child("›"));
            Some([gap.map(IntoElement::into_any_element), Some(name.into_any_element())].into_iter().flatten())
        });
        let kind = around.last().and_then(|&ix| page.symbols.get(ix)).map(|symbol| symbol.kind.word());
        parts::code_font(cx)
            .flex()
            .flex_none()
            .items_center()
            .h(px(grid.line + 4.))
            .w_full()
            .gap_2()
            .pr_3()
            .border_b_1()
            .border_color(p.line)
            .bg(p.raised)
            .child(
                div()
                    .flex_none()
                    .w(px(MARK + grid.number))
                    .text_right()
                    .text_color(p.faint)
                    .child((self.top + 1).to_string()),
            )
            .when(around.is_empty(), |bar| {
                bar.child(div().min_w_0().truncate().pl(px(10.)).text_color(p.faint).child("Outside any block"))
            })
            .when(!around.is_empty(), |bar| {
                bar.child(div().flex_none().pl(px(10.)).text_color(p.faint).children(kind))
                    .child(h_flex().flex_1().min_w_0().overflow_hidden().gap_2().children(names.flatten()))
            })
            .into_any_element()
    }

    fn line_row(&self, page: &Arc<Page>, line: u32, grid: Grid, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let picked = self.picked_lines().is_some_and(|(first, last)| first <= line && line <= last);
        let fold = page.fold_at(line);
        let folded = fold.filter(|_| self.folded.contains(&line));
        let number = div()
            .id(("reader-number", line))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Line {}", line + 1)))
            .flex_none()
            .w(px(grid.number))
            .h_full()
            .text_right()
            .cursor_pointer()
            .text_color(if picked { p.text } else { p.faint })
            .hover(|number| number.text_color(p.text))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.pick(line, event.modifiers().shift, cx);
            }))
            .child((line + 1).to_string());
        parts::code_font(cx)
            .flex()
            .h(px(grid.line))
            .w_full()
            .line_height(px(grid.line))
            .text_color(p.text)
            .when(picked, |row| row.bg(p.lifted))
            .child(self.mark(page, line, p))
            .child(number)
            .child(div().flex_none().w(px(ARROW)).h_full().when_some(fold, |cell, fold| {
                let closed = folded.is_some();
                let verb = if closed { "Unfold" } else { "Fold" };
                let about = SharedString::from(format!("{verb} lines {} to {}", fold.start + 2, fold.end + 1));
                cell.child(
                    h_flex()
                        .id(("reader-fold", line))
                        .role(Role::Button)
                        .aria_label(about.clone())
                        .tooltip(move |window, cx| Tooltip::new(about.clone()).build(window, cx))
                        .size_full()
                        .justify_center()
                        .cursor_pointer()
                        .rounded(px(3.))
                        .hover(|arrow| arrow.bg(p.lifted))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(line, cx)))
                        .child(
                            Icon::new(if closed { IconName::ChevronRight } else { IconName::ChevronDown })
                                .size(px(12.))
                                .text_color(if closed { p.text } else { p.faint }),
                        ),
                )
            }))
            .child(self.text(page, line, grid, folded.map(|fold| fold.end), p, cx))
            .into_any_element()
    }

    /// The text of a line, moved sideways inside its own cell.
    fn text(
        &self,
        page: &Arc<Page>,
        line: u32,
        grid: Grid,
        hides: Option<u32>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = page.line(line);
        let (first, count) = if columns(text) <= LONG {
            (0, usize::MAX)
        } else {
            ((grid.x / grid.letter) as usize, (grid.width / grid.letter) as usize + 2)
        };
        let part = slice(text, first, count);
        let spans = self.colours.get(line as usize).map_or(&[][..], Vec::as_slice);
        let from = spans.partition_point(|(range, _)| range.end <= part.from.start);
        let colours: Vec<_> = spans[from..]
            .iter()
            .take_while(|(range, _)| range.start < part.from.end)
            .filter_map(|(range, color)| Some((part.place(range)?, *color)))
            .collect();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .left(px(first as f32 * grid.letter - grid.x))
                    .h_full()
                    .gap_2()
                    .child(parts::code(&part.text, &colours, &[], p.text))
                    .when_some(hides, |row, end| {
                        let changes = page.runs.iter().filter(|run| run.touches(line + 1, end)).count();
                        let mut label = parts::plural((end - line) as usize, "line");
                        if changes > 0 {
                            label = format!("{label}, {}", parts::plural(changes, "change"));
                        }
                        row.child(
                            div()
                                .id(("reader-hidden", line))
                                .role(Role::Button)
                                .aria_label(SharedString::from(format!("Unfold {label}")))
                                .flex_none()
                                .h(px(grid.line - 4.))
                                .line_height(px(grid.line - 6.))
                                .px(px(6.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(p.line_strong)
                                .text_xs()
                                .text_color(if changes > 0 { p.amber } else { p.muted })
                                .cursor_pointer()
                                .hover(|chip| chip.bg(p.lifted))
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(line, cx)))
                                .child(label),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The thin edge that tells new, changed and removed lines.
    fn mark(&self, page: &Arc<Page>, line: u32, p: Palette) -> AnyElement {
        let old = |mark: gpui_kit::Stateful<gpui_kit::Div>, run: &Run, title: String| {
            if run.old.is_empty() {
                return mark;
            }
            let (old, title) = (Rc::new(run.old.clone()), SharedString::from(title));
            mark.tooltip(move |window, cx| {
                let (old, title) = (old.clone(), title.clone());
                Tooltip::element(move |_, cx| was(&title, &old, cx)).build(window, cx)
            })
        };
        let gone = |run: &Run, below: bool| {
            let mark = div()
                .id(("reader-gone", usize::from(below) + 2 * line as usize))
                .absolute()
                .left_0()
                .w(px(MARK))
                .h(px(7.))
                .map(|mark| if below { mark.bottom_0().flex().items_end() } else { mark.top_0() })
                .child(div().w_full().h(px(3.)).bg(p.coral));
            old(mark, run, format!("Removed {}", parts::plural(run.old.len(), "line")))
        };
        let last = line as usize + 1 == page.lines.len();
        div()
            .relative()
            .flex_none()
            .w(px(MARK))
            .h_full()
            .when_some(page.run_at(line), |cell, run| {
                let tone = if run.mark() == Mark::New { p.leaf } else { p.amber };
                let bar =
                    div().id(("reader-mark", line)).size_full().pl(px(3.)).child(div().w(px(3.)).h_full().bg(tone));
                cell.child(old(bar, run, format!("Before, {}", parts::plural(run.old.len(), "line"))))
            })
            .children(page.gone_at(line).map(|run| gone(run, false)))
            .children(page.gone_at(line + 1).filter(|_| last).map(|run| gone(run, true)))
            .into_any_element()
    }

    pub(super) fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let small = self.width < SMALL;
        let path = self.path.as_deref().unwrap_or("No file");
        let (folder, name) = path.rsplit_once('/').map_or((None, path), |(a, b)| (Some(a), b));
        let status = self.change.as_ref().map(|change| change.status);
        let name = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .overflow_hidden()
            .text_sm()
            .child(div().min_w_0().truncate().child(SharedString::from(name.to_owned())))
            .children(status.map(|status| {
                let word = match status {
                    FileStatus::Added => "New",
                    FileStatus::Deleted => "Deleted",
                    FileStatus::Renamed => "Renamed",
                    FileStatus::Modified => "Changed",
                };
                parts::chip(word, parts::status_color(status, p), p)
            }))
            .children(folder.map(|folder| {
                div().min_w_0().truncate().text_xs().text_color(p.faint).child(SharedString::from(folder.to_owned()))
            }));
        let about = self.page().filter(|_| self.width >= WIDE || small).map(|page| {
            let ending = if page.crlf { ", CRLF" } else { "" };
            div()
                .flex_none()
                .text_xs()
                .text_color(p.faint)
                .child(format!("{}{ending}", parts::plural(page.lines.len(), "line")))
        });
        let bar = |border: bool| {
            h_flex()
                .flex_none()
                .h(px(30.))
                .w_full()
                .gap_2()
                .px_2()
                .when(border, |bar| bar.border_b_1().border_color(p.line))
        };
        if !small {
            return bar(true).child(name).children(about).child(self.actions(p, cx)).into_any_element();
        }
        v_flex()
            .flex_none()
            .w_full()
            .child(
                bar(false)
                    .child(self.pane_button(Pane::Files, "reader-files", "Files", cx))
                    .child(self.pane_button(Pane::Outline, "reader-outline", "Outline", cx))
                    .child(div().flex_1())
                    .when(!self.listing, |bar| bar.child(self.actions(p, cx))),
            )
            .child(bar(true).child(name).children(about))
            .into_any_element()
    }

    fn actions(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = self.page() else { return div().into_any_element() };
        let total = page.runs.len();
        let (before, after, here) = self.stops();
        let steps = (total > 0).then(|| {
            let label = here.map_or_else(|| parts::plural(total, "change"), |ix| format!("{} of {total}", ix + 1));
            h_flex()
                .flex_none()
                .gap_1()
                .child(div().text_xs().text_color(p.muted).child(label))
                .child(
                    Button::new("reader-previous")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ArrowUp)
                        .disabled(before.is_none())
                        .tooltip("Previous change (k)")
                        .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                )
                .child(
                    Button::new("reader-next")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ArrowDown)
                        .disabled(after.is_none())
                        .tooltip("Next change (j)")
                        .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
                )
        });
        let copy = self.picked_lines().map(|(first, last)| {
            let about = if first == last {
                format!("Copy line {}", first + 1)
            } else {
                format!("Copy lines {} to {}", first + 1, last + 1)
            };
            Button::new("reader-copy")
                .ghost()
                .xsmall()
                .icon(IconName::Copy)
                .tooltip(format!("{about}. Shift click a line number to pick more"))
                .on_click(cx.listener(|this, _, _, cx| this.copy(cx)))
        });
        let folds = (!page.folds.is_empty()).then(|| {
            let all = self.folded.len() == page.folds.len();
            h_flex()
                .flex_none()
                .child(
                    Button::new("reader-fold-all")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronRight)
                        .disabled(all)
                        .tooltip("Fold all blocks ([)")
                        .on_click(cx.listener(|this, _, _, cx| this.fold_all(true, cx))),
                )
                .child(
                    Button::new("reader-unfold-all")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronDown)
                        .disabled(self.folded.is_empty())
                        .tooltip("Unfold all blocks (])")
                        .on_click(cx.listener(|this, _, _, cx| this.fold_all(false, cx))),
                )
        });
        h_flex().flex_none().gap_2().children(steps).children(copy).children(folds).into_any_element()
    }

    /// What a reader has to know about the file before trusting what is on screen.
    pub(super) fn notes(&self) -> Vec<SharedString> {
        let mut notes: Vec<SharedString> = Vec::new();
        if let Some(from) = self.change.as_ref().and_then(|change| change.old_path.as_ref()) {
            notes.push(format!("Renamed from {from}.").into());
        }
        let Some(page) = self.page() else { return notes };
        let deleted = self.change.as_ref().is_some_and(|change| change.status == FileStatus::Deleted);
        if page.side == Side::Before {
            notes.push("This file was deleted. You see it as it was before.".into());
        } else if deleted {
            notes.push("The change deleted this file, but it is on disk again. You see it as it is now.".into());
        } else if page.missed > 0 {
            let pieces = parts::plural(page.missed, "piece");
            let verb = if page.missed == 1 { "does" } else { "do" };
            notes.push(
                format!("{pieces} of the change {verb} not match the file as it is now, so nothing is marked there.")
                    .into(),
            );
        }
        if page.lossy {
            notes.push("Some characters are not UTF-8. They show as a replacement sign.".into());
        }
        notes
    }
}

/// The lines that stood here before, for a tooltip.
fn was(title: &SharedString, old: &[String], cx: &App) -> gpui_kit::Div {
    let p = Palette::of(cx);
    let more = old.len().saturating_sub(OLD);
    let lines = old.iter().take(OLD).map(|line| {
        let part = slice(line, 0, 100);
        let text = if part.from.end < line.len() { format!("{}…", part.text) } else { part.text };
        // An empty line has to keep its height.
        div().child(if text.is_empty() { " ".to_owned() } else { text })
    });
    v_flex()
        .gap_1()
        .child(div().text_xs().text_color(p.muted).child(title.clone()))
        .child(parts::code_font(cx).flex().flex_col().children(lines))
        .when(more > 0, |tip| tip.child(div().text_xs().text_color(p.muted).child(format!("and {more} more"))))
}
