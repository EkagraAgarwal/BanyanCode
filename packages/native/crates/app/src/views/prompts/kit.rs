//! Pieces the desk's tools share, so they look like one set.
#![allow(dead_code, reason = "each tool can be left out, and takes only what it needs")]

use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, Hsla, SharedString, Stateful, div, px};

use crate::theme::Palette;

/// A tool's page: scrolls when it is longer than the desk.
pub fn page(id: &'static str) -> Stateful<Div> {
    v_flex().id(id).size_full().overflow_y_scroll().px_3().pb_3().gap_2()
}

/// A tool's page with a fixed top and a list below that scrolls itself.
pub fn fixed() -> Div {
    v_flex().size_full().min_h_0().px_3().pb_2().gap_2()
}

/// A row of controls.
pub fn bar() -> Div {
    h_flex().flex_none().flex_wrap().gap_2()
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().pt_1().text_sm().font_weight(FontWeight::MEDIUM).child(text.into())
}

pub fn hint(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.into())
}

/// Small print: sizes, times, folders.
pub fn small(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_xs().text_color(p.muted).child(text.into())
}

/// Shown in the middle when there is nothing to list, with what to do about it.
pub fn empty(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .flex_1()
        .min_h(px(60.))
        .flex()
        .items_center()
        .justify_center()
        .px_6()
        .text_center()
        .text_sm()
        .text_color(p.faint)
        .child(text.into())
}

/// A bordered block for one item.
pub fn card(p: Palette) -> Div {
    v_flex().w_full().min_w_0().p_2().gap_1().rounded(px(8.)).border_1().border_color(p.line).bg(p.raised)
}

/// A row that can be clicked. Give it an `on_click`.
pub fn row(id: impl Into<gpui_kit::ElementId>, selected: bool, p: Palette) -> Stateful<Div> {
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .px_2()
        .py_1()
        .gap_2()
        .rounded(px(6.))
        .text_sm()
        .cursor_pointer()
        .tab_index(0)
        .when(selected, |row| row.bg(p.lifted))
        .hover(|row| row.bg(p.lifted))
}

/// A short label in a border, such as a state or a kind.
pub fn tag(text: impl Into<SharedString>, color: Hsla, p: Palette) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(5.))
        .border_1()
        .border_color(p.line_strong)
        .text_xs()
        .text_color(color)
        .child(text.into())
}

/// Code or a prompt, as it will be sent.
pub fn quote(text: impl Into<SharedString>, p: Palette, cx: &gpui_kit::App) -> Div {
    div()
        .w_full()
        .min_w_0()
        .p_2()
        .rounded(px(6.))
        .border_1()
        .border_color(p.line)
        .bg(p.bg)
        .font_family(gpui_kit::component::ActiveTheme::theme(cx).mono_font_family.clone())
        .text_size(px(crate::settings::Settings::get(cx).code_font_size))
        .child(text.into())
}

/// A name in the middle weight.
pub fn name(text: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().text_sm().font_medium().child(text.into())
}
