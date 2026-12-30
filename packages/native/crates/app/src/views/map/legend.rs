//! The one-line legend at the map's foot: small squares, no box around it.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Hsla, div, px};

use super::{CodeMap, step_color};
use crate::theme::Palette;

impl CodeMap {
    /// What the colours mean right now: the break distances in break mode,
    /// otherwise rest meaning, plus the selection's own lines when selected.
    pub(super) fn legend(&self, p: Palette, room: f32) -> impl IntoElement + use<> {
        let swatch = |color: Hsla, text: &'static str| {
            h_flex()
                .items_center()
                .gap_1p5()
                .flex_none()
                .child(div().size(px(8.)).flex_none().rounded(px(2.)).bg(color))
                .child(div().text_xs().text_color(p.muted).child(text))
                .into_any_element()
        };
        let mut row = h_flex()
            .absolute()
            .left_2()
            .bottom_2()
            .px_1()
            .py_0p5()
            .rounded(p.corners.normal)
            .bg(p.bg)
            .max_w(px((room - 100.0).max(120.0)))
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_1()
            // A narrow map keeps the colours, which nothing else explains.
            .when(room > 560.0, |row| {
                row.child(div().text_xs().text_color(p.muted).child("Taller blocks are used by more files"))
            });
        if self.kinds_on.iter().all(|on| !*on) {
            row = row.child(div().text_xs().text_color(p.muted).child("No kinds of links are on"));
        }
        if self.break_on {
            row = row
                .child(swatch(p.text, "The change"))
                .child(swatch(p.coral, "Uses it directly"))
                .child(swatch(step_color(&p, 2), "Two steps away"))
                .child(swatch(step_color(&p, 3), "Further"));
        } else {
            row = row.child(swatch(p.coral, "Changed in this session"));
            if self.selected.is_some() {
                row = row.child(swatch(p.sky, "It imports")).child(swatch(p.violet, "Imports it"));
            }
        }
        row
    }
}
