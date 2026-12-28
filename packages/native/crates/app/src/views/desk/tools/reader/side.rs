//! The lists beside the code: files and outline.

use std::ops::Range;

use banyan_client::read::reader::{FileRow, Kind, Side, Symbol};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Hsla, Role, SharedString, div, px, uniform_list};

use super::{Pane, Reader, enclosing};
use crate::theme::Palette;
use crate::views::desk::parts;

const ROW: f32 = 24.0;

fn tone(kind: Kind, p: Palette) -> Hsla {
    match kind {
        Kind::Function => p.lime,
        Kind::Class | Kind::Type => p.sky,
        Kind::Module => p.violet,
        Kind::Test => p.leaf,
        Kind::Heading => p.text,
    }
}

impl Reader {
    /// One of the lists. With `tabs` it can be swapped for the other.
    pub(super) fn side(&mut self, pane: Pane, tabs: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let list = match pane {
            Pane::Files => self.files_pane(p, cx),
            Pane::Outline => self.outline_pane(tabs, p, cx),
        };
        v_flex()
            .size_full()
            .when(self.width < super::SMALL, |side| side.child(self.toolbar(p, cx)))
            .when(tabs, |side| {
                side.child(
                    h_flex()
                        .flex_none()
                        .h(px(30.))
                        .gap_1()
                        .px_1()
                        .border_b_1()
                        .border_color(p.line)
                        .child(self.pane_button(Pane::Files, "reader-files", "Files", cx))
                        .child(self.pane_button(Pane::Outline, "reader-outline", "Outline", cx)),
                )
            })
            .child(div().flex_1().min_h_0().w_full().child(list))
            .into_any_element()
    }

    pub(super) fn pane_button(
        &self,
        pane: Pane,
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Button {
        let small = self.width < super::SMALL;
        let on = self.pane == pane && (!small || self.listing);
        Button::new(id).ghost().xsmall().label(label).selected(on).on_click(cx.listener(move |this, _, _, cx| {
            // When small the same button leads back to the code.
            this.listing = !(this.listing && this.pane == pane);
            this.pane = pane;
            cx.notify();
        }))
    }

    fn files_pane(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.rows.clone();
        let count = rows.len();
        let empty = match (&self.files_failed, count, self.files.is_empty()) {
            (Some(why), ..) => Some(why.clone()),
            (None, 0, true) => Some("This repository has no files yet.".into()),
            (None, 0, false) if self.filter.read(cx).value().is_empty() => {
                Some("Nothing changed. Press Changed again to see every file.".into())
            }
            (None, 0, false) => Some("No file matches the filter.".into()),
            _ => None,
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .p_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.filter).xsmall().cleanable(true)))
                    .child(
                        Button::new("reader-changed")
                            .ghost()
                            .xsmall()
                            .label("Changed")
                            .selected(self.only_changed)
                            .tooltip(if self.only_changed { "Show every file" } else { "Show only changed files" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.only_changed = !this.only_changed;
                                this.list(cx);
                                this.find_row();
                            })),
                    ),
            )
            .children(empty.map(|text: SharedString| div().px_3().py_2().text_sm().text_color(p.muted).child(text)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "reader-file-list",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                range.filter_map(|at| Some(this.file_row(at, rows.get(at)?, p, cx))).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.files_scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.files_scroll),
            )
            .into_any_element()
    }

    fn file_row(&self, at: usize, row: &FileRow, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let base = h_flex()
            .id(("reader-file", at))
            .role(Role::Button)
            .h(px(ROW))
            .w_full()
            .gap_1()
            .pr_2()
            .cursor_pointer()
            .hover(|row| row.bg(p.raised));
        match row {
            FileRow::Folder { path, files, open } => {
                let folder = path.clone();
                let icon = if *open { IconName::ChevronDown } else { IconName::ChevronRight };
                base.pl(px(6.))
                    .text_xs()
                    .text_color(p.muted)
                    .aria_label(SharedString::from(format!("Folder {path}")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.closed_folders.remove(&folder) {
                            this.closed_folders.insert(folder.clone());
                        }
                        this.list(cx);
                    }))
                    .child(Icon::new(icon).size(px(12.)).flex_none().text_color(p.faint))
                    // The end of a path says more than its start.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_start()
                            .child(SharedString::from(path.clone())),
                    )
                    .child(div().flex_none().text_color(p.faint).child(files.to_string()))
                    .into_any_element()
            }
            FileRow::File { path, status } => {
                let (folder, name) = path.rsplit_once('/').map_or(("", path.as_str()), |(a, b)| (a, b));
                let file = path.clone();
                let color = status.map_or(p.text, |status| parts::status_color(status, p));
                base.pl(px(if folder.is_empty() { 8. } else { 22. }))
                    .text_sm()
                    .aria_label(SharedString::from(path.clone()))
                    .when(self.path.as_ref() == Some(path), |row| row.bg(p.lifted))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file(file.clone(), cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(color)
                            .child(SharedString::from(name.to_owned())),
                    )
                    .children(status.map(|status| div().flex_none().text_xs().text_color(color).child(status.letter())))
                    .into_any_element()
            }
        }
    }

    fn outline_pane(&mut self, titled: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let page = self.page().cloned();
        let count = page.as_ref().map_or(0, |page| page.symbols.len());
        let touched = page.as_ref().map_or(0, |page| page.touched.iter().filter(|on| **on).count());
        let here = page.as_ref().and_then(|page| enclosing(&page.symbols, self.top).last().copied());
        let line = match (count, touched) {
            (0, _) => "No functions, types or headings found.".to_owned(),
            (_, 0) => parts::plural(count, "entry").replace("entrys", "entries"),
            _ => format!("{touched} of {count} changed"),
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .min_h(px(30.))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .when(!titled, |head| head.child(div().text_sm().child("Outline")))
                    .child(div().flex_1().min_w_0().text_xs().text_color(p.muted).child(line)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "reader-outline-list",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                let Some(page) = &page else { return Vec::new() };
                                range
                                    .filter_map(|at| {
                                        let touched = page.touched.get(at).copied().unwrap_or(false);
                                        let gone = page.side == Side::Before;
                                        Some(this.symbol_row(
                                            at,
                                            page.symbols.get(at)?,
                                            touched && !gone,
                                            here == Some(at),
                                            p,
                                            cx,
                                        ))
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(&self.outline_scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.outline_scroll),
            )
            .into_any_element()
    }

    fn symbol_row(
        &self,
        at: usize,
        symbol: &Symbol,
        touched: bool,
        here: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = symbol.line;
        let kind = symbol.kind.word();
        let about = format!(
            "{} {}, lines {} to {}{}",
            capital(kind),
            symbol.name,
            line + 1,
            symbol.end + 1,
            if touched { ", changed" } else { "" }
        );
        let about = SharedString::from(about);
        h_flex()
            .id(("reader-symbol", at))
            .role(Role::Button)
            .aria_label(about.clone())
            .tooltip(move |window, cx| Tooltip::new(about.clone()).build(window, cx))
            .h(px(ROW))
            .w_full()
            .gap_1()
            .pr_2()
            .text_sm()
            .cursor_pointer()
            .when(here, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.raised))
            .on_click(cx.listener(move |this, _, _, cx| this.jump(line, cx)))
            .child(div().w(px(3.)).h(px(14.)).flex_none().when(touched, |mark| mark.bg(p.amber)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(4. + f32::from(symbol.depth.min(6)) * 10.))
                    .truncate()
                    .text_color(tone(symbol.kind, p))
                    .child(SharedString::from(symbol.name.clone())),
            )
            .child(div().flex_none().text_xs().text_color(p.faint).child((line + 1).to_string()))
            .into_any_element()
    }
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}
