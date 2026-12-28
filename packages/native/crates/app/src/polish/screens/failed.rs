//! Says when the session list or a session's messages did not load, with a way to ask again.

use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable, StyledExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, div, px, relative, rems};

use crate::polish::Switch;
use crate::state::{AppState, Load};
use crate::theme::Palette;

pub const SWITCH: Switch = Switch {
    id: "load-again",
    label: "Offer to load again",
    hint: "When a session or the list did not load, says why and has a button for it.",
};

pub fn sessions(state: &Entity<AppState>, cx: &App) -> Option<AnyElement> {
    let Load::Failed(reason) = state.read(cx).list_load() else { return None };
    let p = Palette::of(cx);
    SWITCH.on(cx).then(|| {
        div()
            .absolute()
            .top(rems(6.5))
            .left_0()
            .right_0()
            .bottom_0()
            .px_3()
            .bg(p.raised)
            .child(
                v_flex()
                    .items_start()
                    .gap_2()
                    .child(div().text_sm().font_medium().child("The sessions did not load"))
                    .child(div().text_sm().text_color(p.muted).child(reason))
                    .child(again("load-sessions-again", state)),
            )
            .into_any_element()
    })
}

pub fn chat(state: &Entity<AppState>, cx: &App) -> Option<AnyElement> {
    let Load::Failed(reason) = state.read(cx).chat_load() else { return None };
    let p = Palette::of(cx);
    SWITCH.on(cx).then(|| {
        div()
            .absolute()
            .top(px(if state.read(cx).focus.is_some() { 44. } else { 0. }))
            .left_0()
            .right_0()
            .h(relative(0.62))
            .flex()
            .items_end()
            .justify_center()
            .px_6()
            .bg(p.bg)
            .child(
                v_flex()
                    .max_w(px(420.))
                    .pb(relative(0.2))
                    .items_center()
                    .gap_2()
                    .child(div().font_semibold().child("This session did not load"))
                    .child(div().text_sm().text_center().text_color(p.muted).child(reason))
                    .child(div().pt_1().child(again("load-chat-again", state))),
            )
            .into_any_element()
    })
}

fn again(id: &'static str, state: &Entity<AppState>) -> Button {
    let state = state.clone();
    Button::new(id)
        .small()
        .label("Load again")
        .on_click(move |_, _, cx| state.update(cx, |state, cx| state.load_again(cx)))
}
