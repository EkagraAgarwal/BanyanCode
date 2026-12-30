//! The inspector: a fixed column beside the map naming the selected file,
//! who touched it, and the files it imports and is imported by.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, div, px, uniform_list};

use super::{CodeMap, step_color};
use crate::state::Stage;
use crate::theme::Palette;
use crate::words;

pub(super) const ROW: f32 = 28.0;
/// Width of the panel beside the map.
pub(super) const PANEL: f32 = 260.0;
/// Rows shown per list before the rest collapse into one line.
pub(super) const CAP: usize = 100;

#[derive(Clone)]
pub(super) enum InspRow {
    Head(String),
    File {
        ix: u32,
        name: String,
        folder: String,
        path: String,
    },
    /// `placed` rows name the file; the others are already under it.
    Symbol {
        ix: u32,
        placed: bool,
    },
    More(String),
    Empty(&'static str),
}

/// The folder a file sits in, for the muted right-hand side of a list row.
fn folder_of(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((folder, _)) => folder.to_string(),
        None => String::new(),
    }
}

impl CodeMap {
    /// The whole column. The caller docks it beside the map or lays it over.
    pub(super) fn inspector(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let empty = div().into_any_element();
        let Some(graph) = self.graph.clone() else { return empty };
        let Some(ix) = self.selected else { return empty };
        let Some(node) = graph.nodes.get(ix as usize) else { return empty };
        if let Some(symbol) = self.symbol {
            return self.panel(self.symbol_header(symbol, p, cx), self.symbol_rows(symbol), p, cx);
        }
        let moment = self.state.read(cx).moment();
        let folder = folder_of(&node.path);

        let stats = {
            let used_by = self.counted_in(ix);
            let used = if used_by == 1 { "1 file".to_string() } else { format!("{used_by} files") };
            let symbols = match self.symbols.in_file(ix).len() {
                _ if !self.symbols.known() => String::new(),
                1 => " \u{b7} 1 symbol".to_owned(),
                many => format!(" \u{b7} {many} symbols"),
            };
            format!("Used by {used}{symbols}")
        };
        let touched = if self.edited.contains(&ix) {
            let text = match self.notes.get(&ix) {
                Some(note) => format!("Changed by {}", note.who),
                None => "Changed in this session".to_string(),
            };
            div().text_xs().text_color(p.coral).child(text).into_any_element()
        } else {
            match self.notes.get(&ix) {
                Some(note) => div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(format!(
                        "{} \u{b7} {} \u{b7} {} ago",
                        note.who,
                        note.what,
                        words::duration((moment - note.at).max(0.0))
                    ))
                    .into_any_element(),
                None => div()
                    .text_xs()
                    .text_color(p.faint)
                    .child("No agent has touched this file in the open session.")
                    .into_any_element(),
            }
        };

        let mut header = v_flex()
            .gap_1()
            .p_3()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .when(!folder.is_empty(), |head| {
                                head.child(div().text_xs().text_color(p.faint).truncate().child(folder.clone()))
                            })
                            .child(div().text_base().font_semibold().truncate().child(node.name.clone())),
                    )
                    .child(
                        Button::new("map-insp-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("Close")
                            .accessibility_label("Close inspector")
                            .on_click(cx.listener(|this, _, _, cx| this.select(None, cx))),
                    ),
            )
            .child(div().text_xs().text_color(p.muted).child(stats))
            .child(touched);

        if self.path.len() > 1 {
            let first = &graph.nodes[self.path[0] as usize].name;
            let mut chips = h_flex().flex_wrap().items_center().gap_1();
            for (at, step_ix) in self.path.iter().enumerate() {
                let Some(step_node) = graph.nodes.get(*step_ix as usize) else { continue };
                if at > 0 {
                    chips = chips.child(div().text_xs().text_color(p.faint).child("\u{2192}"));
                }
                chips = chips.child(div().text_xs().font_semibold().child(step_node.name.clone()));
                if let Some(dist) = self.steps.get(step_ix)
                    && *dist > 0
                {
                    let color = step_color(&p, *dist);
                    chips = chips.child(
                        div()
                            .px_1()
                            .rounded(p.corners.small)
                            .bg(color.opacity(0.18))
                            .text_xs()
                            .text_color(color)
                            .child(format!("{dist} {}", if *dist == 1 { "step" } else { "steps" })),
                    );
                }
            }
            header = header.child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().font_semibold().child(format!("Path from {first}")))
                    .child(chips),
            );
        }

        let state = self.state.clone();
        header = header.child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new("map-insp-break")
                        .small()
                        .label("What can break")
                        .tooltip("Mark this file and everything that depends on it")
                        .on_click(cx.listener(move |this, _, _, cx| this.break_with(ix, cx))),
                )
                .child(
                    Button::new("map-insp-ask")
                        .ghost()
                        .small()
                        .label("Ask about this file")
                        .tooltip("Ask the agent about this file")
                        .on_click({
                            let ask_path = {
                                let whole = super::paths::resolve(&node.path, &self.root);
                                super::paths::within(&whole, &self.state.read(cx).directory)
                                    .unwrap_or_else(|| whole.clone())
                            };
                            let state = self.state.clone();
                            move |_, _, cx| {
                                let path = ask_path.clone();
                                state.update(cx, |state, cx| state.ask(&path, cx));
                            }
                        }),
                )
                .when(self.edited.contains(&ix), |row| {
                    row.child(
                        Button::new("map-insp-changes")
                            .ghost()
                            .small()
                            .icon(Icon::empty().path("icons/diff.svg"))
                            .label("See changes")
                            .tooltip("See this file's changes in Review")
                            .on_click(move |_, _, cx| {
                                state.update(cx, |state, cx| state.show(Stage::Review, cx));
                            }),
                    )
                }),
        );

        let defined = self.symbols.in_file(ix);
        if !defined.is_empty() {
            let tab = |id: &'static str, label: &'static str, on: bool| {
                Button::new(id).ghost().xsmall().label(label).selected(self.list_symbols == on).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.list_symbols = on;
                        this.insp_scroll.scroll_to_item(0, gpui_kit::ScrollStrategy::Top);
                        cx.notify();
                    },
                ))
            };
            header = header.child(h_flex().mt_1().gap_1().child(tab("map-insp-links", "Files", false)).child(tab(
                "map-insp-symbols",
                "Symbols",
                true,
            )));
        }
        let mut rows: Vec<InspRow> = Vec::new();
        if self.list_symbols && !defined.is_empty() {
            rows.extend(defined.iter().map(|ix| InspRow::Symbol { ix: *ix, placed: false }));
            return self.panel(header, rows, p, cx);
        }
        let all_kinds = self.kinds_on.iter().all(|enabled| *enabled);
        let uses_head = if all_kinds { "Imports" } else { "Uses" };
        let used_by_head = if all_kinds { "Imported by" } else { "Used by" };
        rows.push(InspRow::Head(format!("{} {}", uses_head, self.insp_out.len())));
        if self.insp_out.is_empty() {
            rows.push(InspRow::Empty(if all_kinds { "Imports nothing." } else { "Uses nothing." }));
        } else {
            for (target, _) in self.insp_out.iter().take(CAP) {
                let target_node = &graph.nodes[*target as usize];
                rows.push(InspRow::File {
                    ix: *target,
                    name: target_node.name.clone(),
                    folder: folder_of(&target_node.path),
                    path: target_node.path.clone(),
                });
            }
            if self.insp_out.len() > CAP {
                rows.push(InspRow::More(format!("and {} more", self.insp_out.len() - CAP)));
            }
        }
        rows.push(InspRow::Head(format!("{} {}", used_by_head, self.insp_in.len())));
        if self.insp_in.is_empty() {
            rows.push(InspRow::Empty(if all_kinds { "Nothing imports this file." } else { "Nothing uses this file." }));
        } else {
            for (target, _) in self.insp_in.iter().take(CAP) {
                let target_node = &graph.nodes[*target as usize];
                rows.push(InspRow::File {
                    ix: *target,
                    name: target_node.name.clone(),
                    folder: folder_of(&target_node.path),
                    path: target_node.path.clone(),
                });
            }
            if self.insp_in.len() > CAP {
                rows.push(InspRow::More(format!("and {} more", self.insp_in.len() - CAP)));
            }
        }

        self.panel(header, rows, p, cx)
    }

    /// The header over the rows it is about.
    fn panel(&self, header: impl IntoElement, rows: Vec<InspRow>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .w(px(PANEL))
            .when(self.crowded(), |panel| panel.w_full())
            .h_full()
            .flex_none()
            .bg(p.raised)
            .border_l_1()
            .border_color(p.line)
            .child(header)
            .child(
                uniform_list(
                    "map-insp-list",
                    rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range.filter_map(|at| rows.get(at)).map(|row| this.insp_row(row, p, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.insp_scroll)
                .flex_1()
                .min_h_0(),
            )
            .into_any_element()
    }

    fn insp_row(&self, row: &InspRow, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match row {
            InspRow::Head(text) => div()
                .h(px(ROW))
                .flex()
                .items_center()
                .px_3()
                .text_xs()
                .font_semibold()
                .truncate()
                .child(text.clone())
                .into_any_element(),
            InspRow::More(text) => div()
                .h(px(ROW))
                .flex()
                .items_center()
                .px_3()
                .text_xs()
                .text_color(p.faint)
                .child(text.clone())
                .into_any_element(),
            InspRow::Empty(text) => div()
                .h(px(ROW))
                .flex()
                .items_center()
                .px_3()
                .text_xs()
                .text_color(p.faint)
                .child(*text)
                .into_any_element(),
            InspRow::Symbol { ix, placed } => self.symbol_row(*ix, *placed, p, cx),
            InspRow::File { ix, name, folder, path } => {
                let ix = *ix;
                Button::new(SharedString::from(format!("map-insp-file-{ix}")))
                    .ghost()
                    .small()
                    .w_full()
                    .h(px(ROW))
                    .tooltip(path.clone())
                    .accessibility_label(format!("{name}, {path}"))
                    .child(
                        div().w_full().child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().min_w_0().truncate().text_sm().child(name.clone()))
                                .when(!folder.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .max_w(px(96.))
                                            .flex_none()
                                            .truncate()
                                            .text_xs()
                                            .text_color(p.faint)
                                            .child(folder.clone()),
                                    )
                                }),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(Some(ix), cx);
                        this.fly_to(ix, cx);
                    }))
                    .into_any_element()
            }
        }
    }
}
