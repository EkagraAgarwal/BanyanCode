//! A field over a list, with an optional preview beside it. Search, bookmarks and the rest share it.

use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, HighlightStyle, Hsla, ScrollStrategy, SharedString, StyledText,
    Subscription, UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::theme::Palette;

const ROW: f32 = 44.;
const HEADER: f32 = 30.;

#[derive(Clone, Default)]
pub struct Row {
    /// A section title. It cannot be picked.
    pub header: bool,
    pub dot: Option<Hsla>,
    pub label: SharedString,
    /// Byte ranges of the label that matched.
    pub marks: Vec<std::ops::Range<usize>>,
    pub detail: SharedString,
    pub detail_marks: Vec<std::ops::Range<usize>>,
    /// Quiet text on the right, such as a time.
    pub side: SharedString,
}

/// Byte ranges for the characters a fuzzy matcher picked out.
pub fn ranges(text: &str, picked: &[u32]) -> Vec<std::ops::Range<usize>> {
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for (ix, (at, letter)) in text.char_indices().enumerate() {
        if !picked.contains(&(ix as u32)) {
            continue;
        }
        let end = at + letter.len_utf8();
        match ranges.last_mut() {
            Some(last) if last.end == at => last.end = end,
            _ => ranges.push(at..end),
        }
    }
    ranges
}

pub trait Source: Sized + 'static {
    fn placeholder(&self) -> SharedString;
    /// The rows for what is typed. Called on every change and after [`Picker::refresh`].
    fn rows(&mut self, query: &str, window: &mut Window, cx: &mut Context<Picker<Self>>) -> Vec<Row>;
    /// Enter or a click. The dialog is already closing. `second` is with ctrl or cmd held.
    fn pick(&mut self, ix: usize, second: bool, window: &mut Window, cx: &mut Context<Picker<Self>>);
    /// Shown beside the list when the window is wide enough.
    fn preview(&mut self, _ix: usize, _window: &mut Window, _cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        None
    }
    fn has_preview(&self) -> bool {
        false
    }
    /// Filters and the like, between the field and the list.
    fn above(&mut self, _window: &mut Window, _cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        None
    }
    /// One quiet line under the list.
    fn hint(&self, _cx: &App) -> SharedString {
        SharedString::default()
    }
    fn empty(&self, query: &str) -> SharedString {
        if query.is_empty() { "Nothing here yet.".into() } else { "Nothing matches.".into() }
    }
}

pub struct Picker<S: Source> {
    pub source: S,
    pub input: Entity<InputState>,
    rows: Vec<Row>,
    selected: usize,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl<S: Source> Picker<S> {
    /// Opens the picker as a dialog with the field focused.
    pub fn open(source: S, query: &str, window: &mut Window, cx: &mut App) -> Entity<Self> {
        if window.has_active_dialog(cx) {
            window.close_all_dialogs(cx);
        }
        let view = cx.new(|cx| Self::new(source, query.to_owned(), window, cx));
        let (shown, input) = (view.clone(), view.read(cx).input.clone());
        let wide = view.read(cx).source.has_preview();
        window.open_dialog(cx, move |dialog: Dialog, window, _| {
            let most = if wide { px(1040.) } else { px(680.) };
            dialog
                .w((window.viewport_size().width - px(48.)).min(most))
                .margin_top(window.viewport_size().height * 0.1)
                .close_button(false)
                .child(shown.clone())
        });
        // The dialog takes focus as it opens, so the field asks for it afterwards.
        window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
        view
    }

    fn new(source: S, query: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = source.placeholder();
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.clone()).default_value(query.clone()));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh(window, cx);
                this.selected = this.step_from(this.rows.len().wrapping_sub(1), 1);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
        });
        let mut this = Self {
            source,
            input,
            rows: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            _subscription: subscription,
        };
        this.refresh(window, cx);
        this
    }

    pub fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Asks the source again, for results that arrived later or a filter that changed.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.rows = self.source.rows(&query, window, cx);
        if self.rows.get(self.selected).is_none_or(|row| row.header) {
            self.selected = self.step_from(self.rows.len().wrapping_sub(1), 1);
        }
        cx.notify();
    }

    fn step_from(&self, from: usize, by: isize) -> usize {
        let count = self.rows.len() as isize;
        let mut at = from as isize;
        for _ in 0..count {
            at = (at + by).rem_euclid(count);
            if !self.rows[at as usize].header {
                return at as usize;
            }
        }
        0
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        self.selected = self.step_from(self.selected, by);
        // Keep a section title in sight above its first row.
        let above = self.selected.saturating_sub(1);
        if self.rows[above].header {
            self.scroll.scroll_to_item(above, ScrollStrategy::Nearest);
        }
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn choose(&mut self, ix: usize, second: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.get(ix).is_none_or(|row| row.header) {
            return;
        }
        window.close_dialog(cx);
        self.source.pick(ix, second, window, cx);
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let row = &self.rows[ix];
        if row.header {
            return h_flex()
                .h(px(ROW))
                .pt(px(ROW - HEADER))
                .px_2()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.faint)
                .child(row.label.clone())
                .into_any_element();
        }
        let marked = |text: &SharedString, marks: &[std::ops::Range<usize>]| {
            let style = HighlightStyle { color: Some(p.lime), ..HighlightStyle::default() };
            StyledText::new(text.clone()).with_highlights(marks.iter().cloned().map(|range| (range, style)))
        };
        h_flex()
            .id(("find-row", ix))
            .role(gpui_kit::Role::ListBoxOption)
            .aria_selected(ix == self.selected)
            .h(px(ROW))
            .w_full()
            .px_2()
            .gap_3()
            .rounded(p.corners.normal)
            .cursor_pointer()
            .when(ix == self.selected, |line| line.bg(p.lifted))
            .hover(|line| line.bg(p.lifted))
            .children(row.dot.map(|color| div().size(px(8.)).flex_none().rounded_full().bg(color)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_sm().child(marked(&row.label, &row.marks)))
                    .when(!row.detail.is_empty(), |lines| {
                        lines.child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(p.muted)
                                .child(marked(&row.detail, &row.detail_marks)),
                        )
                    }),
            )
            .child(div().flex_none().text_xs().text_color(p.faint).child(row.side.clone()))
            .on_click(cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                this.choose(ix, event.modifiers().secondary(cx), window, cx)
            }))
            .into_any_element()
    }
}

impl<S: Source> Render for Picker<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let size = window.viewport_size();
        let height = (size.height * 0.6).min(px(520.));
        let above = self.source.above(window, cx);
        let shows = self.rows.get(self.selected).is_some_and(|row| !row.header);
        let preview = if shows && self.source.has_preview() && size.width >= px(820.) {
            self.source.preview(self.selected, window, cx)
        } else {
            None
        };
        let query = self.query(cx);
        let hint = self.source.hint(cx);
        let list = if self.rows.is_empty() {
            div().p_2().text_sm().text_color(p.faint).child(self.source.empty(&query)).into_any_element()
        } else {
            uniform_list(
                "find-rows",
                self.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range.map(|ix| this.row(ix, cx)).collect::<Vec<_>>()
                }),
            )
            .size_full()
            .track_scroll(&self.scroll)
            .into_any_element()
        };
        v_flex()
            .gap_2()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                cx.stop_propagation();
                this.choose(this.selected, enter.secondary, window, cx);
            }))
            .capture_action(cx.listener(|_, _: &Escape, window, cx| window.close_dialog(cx)))
            .child(Input::new(&self.input))
            .children(above)
            .child(
                h_flex()
                    .h(height)
                    .items_stretch()
                    .gap_3()
                    .child(div().flex_1().min_w_0().h_full().child(list))
                    .children(preview.map(|preview| {
                        div()
                            .id("find-preview")
                            .w(gpui_kit::relative(0.46))
                            .flex_none()
                            .h_full()
                            .p_3()
                            .rounded(p.corners.large)
                            .border_1()
                            .border_color(p.line)
                            .bg(p.bg)
                            .overflow_y_scroll()
                            .child(preview)
                    })),
            )
            .when(!hint.is_empty(), |view| view.child(div().px_2().text_xs().text_color(p.faint).child(hint)))
    }
}

#[cfg(test)]
mod tests {
    use super::ranges;

    #[test]
    fn neighbouring_letters_become_one_range() {
        assert_eq!(ranges("berth.ts", &[0, 1, 2, 6]), [0..3, 6..7]);
        assert_eq!(ranges("é_a", &[0, 2]), [0..2, 3..4]);
        assert!(ranges("abc", &[]).is_empty());
    }
}
