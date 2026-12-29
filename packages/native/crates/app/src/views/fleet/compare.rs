//! The race lanes' diffs, file by file, side by side.

use std::collections::BTreeSet;

use banyan_client::model::FileDiff;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, div, px};

use crate::theme::Palette;

pub struct CompareLane {
    pub label: String,
    pub files: Vec<FileDiff>,
}

pub fn compare_view(p: Palette, lanes: &[CompareLane]) -> AnyElement {
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for lane in lanes {
        for file in &lane.files {
            names.insert(file.file.as_str());
        }
    }
    if names.is_empty() {
        return div()
            .text_sm()
            .text_color(p.muted)
            .child("No diffs yet. Run Compare again once a lane has changed a file.")
            .into_any_element();
    }
    let columns = lanes.iter().map(|lane| {
        let rows = names.iter().map(|name| {
            let found = lane.files.iter().find(|file| file.file == *name);
            let mut row = v_flex().gap_1().child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(name.to_string()))
                    .child(match found {
                        Some(file) => {
                            div().text_xs().text_color(p.leaf).child(format!("+{}", file.additions)).into_any_element()
                        }
                        None => div().text_xs().text_color(p.faint).child("-").into_any_element(),
                    })
                    .child(match found {
                        Some(file) => {
                            div().text_xs().text_color(p.coral).child(format!("-{}", file.deletions)).into_any_element()
                        }
                        None => div().text_xs().text_color(p.faint).child("-").into_any_element(),
                    }),
            );
            if let Some(file) = found {
                for line in file.patch.lines().take(5) {
                    row = row.child(div().text_xs().text_color(p.muted).truncate().child(line.to_owned()));
                }
            }
            row
        });
        v_flex()
            .w(px(300.))
            .flex_none()
            .gap_3()
            .p_3()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line)
            .bg(p.raised)
            .child(div().font_medium().child(lane.label.clone()))
            .children(rows)
            .into_any_element()
    });
    div().id("race-compare-scroll").overflow_x_scrollbar().child(h_flex().gap_3().children(columns)).into_any_element()
}
