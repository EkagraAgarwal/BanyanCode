//! What the grove says while no session is open: what grows here, and how to go on.

use banyan_client::Id;
use banyan_client::failure::span;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Role, SharedString, div, px};

use crate::polish::Switch;
use crate::state::{AppState, Connection, Load, now};
use crate::theme::Palette;

pub const SWITCH: Switch = Switch {
    id: "empty-grove",
    label: "Give the empty grove a next step",
    hint: "With no session open, the grove says what it shows and offers your latest sessions.",
};

const RECENT: usize = 3;

pub fn card(state: &Entity<AppState>, cx: &App) -> Option<AnyElement> {
    let known = state.read(cx);
    let here = matches!(known.connection, Connection::Live | Connection::Demo) && known.list_load() == Load::Ready;
    if !SWITCH.on(cx) || known.active.is_some() || !here {
        return None;
    }
    let p = Palette::of(cx);
    let recent: Vec<(Id, SharedString, SharedString)> = known
        .store
        .roots()
        .into_iter()
        .take(RECENT)
        .map(|session| {
            let title = session.info.title.clone().filter(|title| !title.is_empty());
            let age = (now() - session.info.time.updated) / 1000.0;
            (
                session.info.id.clone(),
                title.unwrap_or_else(|| "Untitled session".into()).into(),
                format!("{} ago", span(age)).into(),
            )
        })
        .collect();
    let next = if recent.is_empty() {
        "Write what you want done in the chat to plant the first one."
    } else {
        "Write in the chat to plant a new one, or go on where you left off."
    };
    let rows = recent.into_iter().map(|(id, title, age)| {
        let state = state.clone();
        h_flex()
            .id(SharedString::from(format!("recent-{id}")))
            .role(Role::Button)
            .aria_label(title.clone())
            .h(px(34.))
            .px_3()
            .gap_3()
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .child(div().flex_1().min_w_0().truncate().text_sm().child(title))
            .child(div().flex_none().text_xs().text_color(p.faint).child(age))
            .on_click(move |_, _, cx| state.update(cx, |state, cx| state.open(id.clone(), cx)))
    });
    let card = v_flex()
        .w_full()
        .max_w(px(420.))
        .occlude()
        .rounded(px(12.))
        .border_1()
        .border_color(p.line)
        .bg(p.raised)
        .child(
            v_flex()
                .p_4()
                .pb_3()
                .gap_1()
                .child(div().font_semibold().child("Every session grows a tree"))
                .child(
                    div().text_sm().text_color(p.muted).child("Each agent is a limb and each step it takes is a leaf."),
                )
                .child(div().text_sm().text_color(p.muted).child(next)),
        )
        .when(rows.len() > 0, |card| card.child(v_flex().p_1().border_t_1().border_color(p.line).children(rows)));
    Some(div().absolute().top_3().left_0().right_0().px_4().flex().justify_center().child(card).into_any_element())
}
