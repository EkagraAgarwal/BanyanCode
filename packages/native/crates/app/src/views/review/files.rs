//! The list of changed files, as a tree of folders or flat.

use std::cmp::Ordering;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::{IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, SharedString, div, px, uniform_list};

use super::Review;
use super::patch::Status;
use crate::theme::Palette;

const ROW: f32 = 26.0;

/// Folders before files at every level, then by name.
pub(super) fn order(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.split('/').peekable(), b.split('/').peekable());
    loop {
        let (Some(x), Some(y)) = (a.next(), b.next()) else { return Ordering::Equal };
        let folders = b.peek().is_some().cmp(&a.peek().is_some());
        let found = folders.then_with(|| x.cmp(y));
        if found != Ordering::Equal {
            return found;
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Row {
    Folder { name: String, depth: usize },
    File { ix: usize, depth: usize },
}

/// Lays sorted paths out as rows, with each folder named once above its files.
pub(super) fn rows(paths: &[(usize, &str)], tree: bool) -> Vec<Row> {
    if !tree {
        return paths.iter().map(|&(ix, _)| Row::File { ix, depth: 0 }).collect();
    }
    let mut rows = Vec::new();
    let mut open: Vec<&str> = Vec::new();
    for &(ix, path) in paths {
        let mut folders: Vec<&str> = path.split('/').collect();
        folders.pop();
        let shared = open.iter().zip(&folders).take_while(|(a, b)| a == b).count();
        for (depth, name) in folders.iter().enumerate().skip(shared) {
            rows.push(Row::Folder { name: (*name).to_owned(), depth });
        }
        rows.push(Row::File { ix, depth: folders.len() });
        open = folders;
    }
    rows
}

impl Review {
    /// Indices of the files that pass the filter, in list order.
    pub(super) fn filtered(&self, cx: &App) -> Vec<usize> {
        let query = self.filter.read(cx).value().to_lowercase();
        (0..self.files.len()).filter(|&ix| self.files[ix].path.to_lowercase().contains(&query)).collect()
    }

    pub(super) fn file_pane(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let paths: Vec<(usize, &str)> =
            self.filtered(cx).into_iter().map(|ix| (ix, self.files[ix].path.as_str())).collect();
        // A stacked list is short, so folders would push the files out of sight.
        let rows = rows(&paths, self.tree && !self.stacked);
        let empty = rows.is_empty();
        let count = rows.len();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .p_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.filter).xsmall()))
                    .when(!self.stacked, |bar| {
                        bar.child(
                            Button::new("tree-view")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Folder)
                                .selected(self.tree)
                                .tooltip(if self.tree { "Show a flat list" } else { "Group by folder" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.tree = !this.tree;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(empty, |pane| {
                pane.child(div().px_3().py_2().text_sm().text_color(p.faint).child("No file matches the filter."))
            })
            .child(
                uniform_list(
                    "review-files",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range.filter_map(|at| rows.get(at)).map(|row| this.file_row(row, p, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.list_scroll)
                .flex_1()
                .min_h_0(),
            )
            .into_any_element()
    }

    fn file_row(&self, row: &Row, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let indent = |depth: usize| px(8. + depth as f32 * 10.);
        let (ix, depth) = match row {
            Row::Folder { name, depth } => {
                return div()
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .pl(indent(*depth))
                    .text_xs()
                    .text_color(p.faint)
                    .child(SharedString::from(format!("{name}/")))
                    .into_any_element();
            }
            Row::File { ix, depth } => (*ix, *depth),
        };
        let Some(file) = self.files.get(ix) else { return div().h(px(ROW)).into_any_element() };
        let name = if self.tree && !self.stacked {
            file.path.rsplit('/').next().unwrap_or(&file.path).to_owned()
        } else {
            file.path.clone()
        };
        let seen = self.is_seen(file);
        let tone = match file.status {
            Status::Added => p.leaf,
            Status::Deleted => p.coral,
            Status::Modified => p.amber,
        };
        h_flex()
            .id(SharedString::from(format!("file-{}", file.path)))
            .h(px(ROW))
            .w_full()
            .gap_1()
            .pl(indent(depth))
            .pr_2()
            .text_sm()
            .cursor_pointer()
            .when(ix == self.file, |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.raised))
            .on_click(cx.listener(move |this, _, _, cx| this.open_file(ix, cx)))
            .child(div().w(px(12.)).flex_none().text_xs().text_color(tone).child(file.status.letter()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if seen { p.muted } else { p.text })
                    .child(SharedString::from(name)),
            )
            .child(div().flex_none().text_xs().text_color(p.leaf).child(format!("+{}", file.additions)))
            .child(div().flex_none().text_xs().text_color(p.coral).child(format!("−{}", file.deletions)))
            .child(
                Button::new(("seen", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Check)
                    .selected(seen)
                    .when(!seen, |button| button.text_color(p.line_strong))
                    .tooltip(if seen { "Seen. Click to clear (v)" } else { "Mark as seen (v)" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_seen(ix, cx);
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_each_folder_once() {
        let mut paths = ["z.txt", "src/b.ts", "src/a/c.ts"];
        paths.sort_by(|a, b| order(a, b));
        assert_eq!(paths, ["src/a/c.ts", "src/b.ts", "z.txt"]);
        let paths: Vec<_> = paths.into_iter().enumerate().collect();
        let folders = rows(&paths, true).iter().filter(|row| matches!(row, Row::Folder { .. })).count();
        assert_eq!(folders, 2);
    }
}
