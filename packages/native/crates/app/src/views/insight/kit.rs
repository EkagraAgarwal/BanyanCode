//! The few parts every lens draws with, so they look like one tool.

use banyan_client::{Id, Millis};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Entity, FontWeight, Hsla, SharedString, Stateful, div, px, relative};

use crate::state::AppState;
use crate::theme::Palette;

/// The scrolling page a lens lives on. A grid, because a flex column would squash charts and bars
/// instead of scrolling.
pub fn page(id: &'static str) -> Stateful<Div> {
    div().id(id).size_full().overflow_y_scroll().grid().grid_cols(1).content_start().p_4().gap_4()
}

pub fn title(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.text).child(text.into())
}

pub fn note(text: impl Into<SharedString>, p: Palette) -> Div {
    div().text_sm().text_color(p.muted).child(text.into())
}

/// What a lens says when it has nothing to show, and why.
pub fn empty(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .child(div().max_w(px(420.)).text_center().text_sm().text_color(p.muted).child(text.into()))
}

pub fn card(p: Palette, cx: &App) -> Div {
    v_flex().p_3().gap_2().rounded(p.corners.large).border_1().border_color(p.line).bg(Palette::sheer(p.raised, cx))
}

/// A number with its name under it.
pub fn stat(value: impl Into<SharedString>, label: impl Into<SharedString>, tone: Hsla, p: Palette, cx: &App) -> Div {
    card(p, cx)
        .gap_0()
        .flex_1()
        .min_w(px(120.))
        .child(div().text_xl().font_weight(FontWeight::MEDIUM).text_color(tone).child(value.into()))
        .child(div().text_xs().text_color(p.muted).child(label.into()))
}

/// A flat bar filled to `share`, 0 to 1.
pub fn bar(share: f32, color: Hsla, p: Palette) -> Div {
    div()
        .h(px(6.))
        .w_full()
        .rounded(p.corners.small)
        .bg(p.lifted)
        .child(div().h_full().rounded(p.corners.small).bg(color).w(relative(share.clamp(0.0, 1.0))))
}

pub fn dot(color: Hsla) -> Div {
    div().size(px(7.)).flex_none().rounded_full().bg(color)
}

pub fn chip(text: impl Into<SharedString>, tone: Hsla, p: Palette) -> Div {
    h_flex()
        .flex_none()
        .px_2()
        .h(px(20.))
        .rounded(p.corners.normal)
        .bg(p.lifted)
        .text_xs()
        .text_color(tone)
        .child(text.into())
}

/// A row that can be clicked and reached with the keyboard. Add the click handler.
pub fn row(id: impl Into<gpui_kit::ElementId>, label: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .tab_index(0)
        .px_2()
        .py_1()
        .gap_2()
        .rounded(p.corners.normal)
        .cursor_pointer()
        .hover(|row| row.bg(p.lifted))
        .focus_visible(|row| row.bg(p.lifted))
}

/// "$0.62", "$0.004", "$12.40".
pub fn money(dollars: f64) -> String {
    match dollars {
        d if d <= 0.0 => "$0.00".into(),
        d if d < 0.01 => format!("${d:.4}"),
        d => format!("${d:.2}"),
    }
}

/// "950", "12.4k", "1.2M".
pub fn count(tokens: f64) -> String {
    match tokens {
        t if t < 1_000.0 => format!("{t:.0}"),
        t if t < 1_000_000.0 => format!("{:.1}k", t / 1_000.0),
        t => format!("{:.1}M", t / 1_000_000.0),
    }
}

/// Takes the whole window to a moment of one agent: the chat, the tree and the time bar follow.
/// Opens the lead, focuses `session` in it, and looks at `at`. The caller names the lead because
/// a subagent of a session that was never opened is not in the store yet, so the store cannot
/// tell which lead it belongs to. Returns the chase to keep loading older steps until `at` is
/// loaded, if it is not already. The opening is the shared `AppState::open_at` that search also
/// uses; only the chase differs, as search chases a named message and reveals files.
pub fn go_to(
    state: &Entity<AppState>,
    root: &Id,
    session: &Id,
    at: Option<Millis>,
    cx: &mut App,
) -> Option<(Id, Millis)> {
    let mut chase = at.map(|at| (session.clone(), at));
    state.update(cx, |state, cx| state.open_at(Some(root), session, at, cx));
    pursue(state, &mut chase, cx);
    chase
}

/// Loads older steps while the moment being looked at is not loaded yet.
pub fn pursue(state: &Entity<AppState>, chase: &mut Option<(Id, Millis)>, cx: &mut App) {
    let Some((session, at)) = chase.clone() else { return };
    let shared = state.clone();
    {
        let state = shared.read(cx);
        if state.shown() != Some(&session) || state.playhead != Some(at) {
            *chase = None;
            return;
        }
        let Some(transcript) = state.store.transcript(&session) else { return };
        let Some(oldest) = transcript.messages.first().map(|message| message.time.created) else { return };
        if transcript.older.is_none() || oldest <= at {
            *chase = None;
            return;
        }
    }
    cx.defer(move |cx| shared.update(cx, |state, cx| state.load_older(&session, cx)));
}
