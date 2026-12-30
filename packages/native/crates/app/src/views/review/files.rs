//! The list of changed files, as a tree of folders or flat.

use std::cmp::Ordering;
use std::collections::HashMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Role, SharedString, div, px, uniform_list};

use super::Review;
use super::patch::Status;
use crate::state::PointedFile;
use crate::theme::Palette;
use crate::views::look;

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
    Folder {
        name: String,
        depth: usize,
    },
    /// The agent who edited the files below, or "Other changes".
    Heading {
        name: String,
    },
    File {
        ix: usize,
        depth: usize,
    },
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

/// Lays paths out flat under their author's heading, first author first and
/// the unclaimed files last under "Other changes". One group needs no heading.
pub(super) fn grouped_rows(paths: &[(usize, &str)], headings: &HashMap<String, String>) -> Vec<Row> {
    let mut order: Vec<Option<String>> = Vec::new();
    for &(_, path) in paths {
        let heading = headings.get(path).cloned();
        if !order.contains(&heading) {
            order.push(heading);
        }
    }
    if order.len() < 2 {
        return rows(paths, false);
    }
    order.sort_by_key(|heading| heading.is_none());
    let mut grouped = Vec::new();
    for heading in &order {
        grouped.push(Row::Heading { name: heading.clone().unwrap_or_else(|| "Other changes".to_owned()) });
        let group: Vec<(usize, &str)> =
            paths.iter().copied().filter(|&(_, path)| headings.get(path) == heading.as_ref()).collect();
        grouped.extend(rows(&group, false));
    }
    grouped
}

impl Review {
    /// Indices of the files that pass the filter, in list order.
    pub(super) fn filtered(&self, cx: &App) -> Vec<usize> {
        let query = self.filter.read(cx).value().to_lowercase();
        (0..self.files.len()).filter(|&ix| self.files[ix].path.to_lowercase().contains(&query)).collect()
    }

    pub(super) fn file_pane(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        self.refresh_authors(cx);
        let paths: Vec<(usize, &str)> =
            self.filtered(cx).into_iter().map(|ix| (ix, self.files[ix].path.as_str())).collect();
        let headings: HashMap<String, String> = self
            .files
            .iter()
            .filter_map(|file| self.authors.get(&file.path).map(|id| (file.path.clone(), self.author_label(id, cx))))
            .collect();
        // In the flat list, files sit under who edited them. The folder tree
        // keeps its own grouping. A stacked list is short, so folders would
        // push the files out of sight.
        let rows = if !self.tree && !headings.is_empty() {
            grouped_rows(&paths, &headings)
        } else {
            rows(&paths, self.tree && !self.stacked)
        };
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
            Row::Heading { name } => {
                return div()
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .px_2()
                    .text_xs()
                    .font_semibold()
                    .text_color(p.muted)
                    .child(SharedString::from(name.clone()))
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
        let shared_tip = self
            .shared
            .iter()
            .find(|shared| shared.path == file.path)
            .map(|shared| (shared.editors.len(), format!("Changed by {}", self.editor_line(shared, cx))));
        h_flex()
            .id(SharedString::from(format!("file-{}", file.path)))
            .role(Role::ListItem)
            .aria_label(SharedString::from(file.path.clone()))
            .aria_selected(ix == self.file)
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
            .on_hover(look::pointing(&self.state, {
                let path = file.path.clone();
                move |state| Some(PointedFile { folder: state.directory.clone(), path: path.clone(), lines: None })
            }))
            .child(div().w(px(12.)).flex_none().text_xs().text_color(tone).child(file.status.letter()))
            .when(self.running_edits.contains(&file.path), |row| {
                row.child(div().w(px(7.)).h(px(7.)).flex_none().rounded_full().bg(p.sky))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if seen { p.muted } else { p.text })
                    .child(SharedString::from(name)),
            )
            .when_some(shared_tip, |row, (editors, tip)| {
                row.child(
                    div()
                        .id(("shared", ix))
                        .flex_none()
                        .px_1()
                        .rounded(p.corners.small)
                        .border_1()
                        .border_color(p.amber)
                        .text_xs()
                        .text_color(p.amber)
                        .child(editors.to_string())
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                )
            })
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

    #[test]
    fn groups_files_under_their_author() {
        let paths: Vec<(usize, &str)> =
            ["src/a.ts", "src/b.ts", "src/c.ts", "src/d.ts"].iter().enumerate().map(|(ix, path)| (ix, *path)).collect();
        let headings = HashMap::from([
            ("src/a.ts".to_owned(), "Server".to_owned()),
            ("src/d.ts".to_owned(), "Server".to_owned()),
            ("src/b.ts".to_owned(), "Tests".to_owned()),
        ]);
        let grouped = grouped_rows(&paths, &headings);
        assert_eq!(
            grouped,
            [
                Row::Heading { name: "Server".to_owned() },
                Row::File { ix: 0, depth: 0 },
                Row::File { ix: 3, depth: 0 },
                Row::Heading { name: "Tests".to_owned() },
                Row::File { ix: 1, depth: 0 },
                Row::Heading { name: "Other changes".to_owned() },
                Row::File { ix: 2, depth: 0 },
            ]
        );
        // One author for every file: no headings at all.
        let one = HashMap::from([("src/a.ts".to_owned(), "Server".to_owned())]);
        let single = grouped_rows(&[(0, "src/a.ts")], &one);
        assert_eq!(single, [Row::File { ix: 0, depth: 0 }]);
    }
}
