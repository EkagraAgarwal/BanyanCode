//! The numbers of both sides as bars that grow away from the middle.

use banyan_client::ToolKind;
use banyan_client::lab::twins::Totals;
use banyan_client::lab::twins::attempt::KINDS;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Hsla, SharedString, div, px, relative};

use crate::theme::Palette;
use crate::words;

struct Row {
    name: &'static str,
    color: Hsla,
    values: [f64; 2],
    text: fn(f64) -> String,
}

/// `whole` holds both ends, so a bar shows how far its side has come and rows never come and go.
pub fn bars(p: Palette, now: &[Totals; 2], whole: &[Totals; 2]) -> impl IntoElement + use<> {
    let count = |value: f64| format!("{value:.0}");
    let row = |name, color, text: fn(f64) -> String, value: &dyn Fn(&Totals) -> f64| {
        let top = value(&whole[0]).max(value(&whole[1]));
        (top > 0.0).then(|| (Row { name, color, values: [value(&now[0]), value(&now[1])], text }, top))
    };
    let mut rows = vec![
        row("Time", p.lime, words::duration, &|one| one.time),
        row("Cost", p.lime, |value| format!("${value:.2}"), &|one| one.cost),
        row("Tokens", p.lime, tokens, &|one| one.tokens),
        row("Steps", p.lime, count, &|one| one.calls as f64),
    ];
    rows.extend(
        KINDS.iter().enumerate().map(|(ix, kind)| row(name(*kind), p.tool(*kind), count, &|one| one.kinds[ix] as f64)),
    );
    rows.push(row("Failures", p.coral, count, &|one| one.failures as f64));
    rows.push(row("Files edited", p.leaf, count, &|one| one.files.len() as f64));
    v_flex().gap_1().children(rows.into_iter().flatten().map(|(row, top)| line(p, &row, top)))
}

fn line(p: Palette, row: &Row, top: f64) -> impl IntoElement + use<> {
    let side = |value: f64, left: bool| {
        let share = (value / top).clamp(0.0, 1.0) as f32;
        let bar = div().h(px(10.)).w(relative(share)).min_w(px(if value > 0.0 { 2. } else { 0. })).bg(row.color);
        let track = h_flex().flex_1().min_w_0().when(left, |track| track.justify_end()).child(bar.rounded(px(2.)));
        let number = div().w(px(50.)).flex_none().text_xs().child(SharedString::from((row.text)(value)));
        let half = h_flex().flex_1().min_w_0().gap_1p5();
        if left { half.child(number).child(track) } else { half.child(track).child(number.text_right()) }
    };
    h_flex()
        .h(px(20.))
        .flex_none()
        .gap_2()
        .child(side(row.values[0], true))
        .child(div().w(px(78.)).flex_none().text_center().text_xs().text_color(p.muted).child(row.name))
        .child(side(row.values[1], false))
}

fn tokens(value: f64) -> String {
    match value {
        value if value >= 1_000_000.0 => format!("{:.1}M", value / 1_000_000.0),
        value if value >= 1000.0 => format!("{:.0}k", value / 1000.0),
        value => format!("{value:.0}"),
    }
}

fn name(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "Reads",
        ToolKind::Search => "Searches",
        ToolKind::Edit => "Edits",
        ToolKind::Shell => "Commands",
        ToolKind::Verify => "Checks",
        ToolKind::Web => "Web",
        ToolKind::Agent => "Helpers",
        ToolKind::Other => "Other",
    }
}

/// The heading over a list, with how many there are.
pub fn heading(text: impl Into<SharedString>) -> impl IntoElement {
    div().text_xs().font_medium().child(text.into())
}
