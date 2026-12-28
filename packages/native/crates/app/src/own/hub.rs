//! The settings page that lists every optional feature with its switch.

use gpui_kit::component::button::Button;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Entity, SharedString, div};

use crate::own::{self, FEATURES};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;

pub fn page(state: &Entity<AppState>, p: Palette, cx: &App) -> Div {
    let settings = Settings::get(cx);
    let rows = FEATURES.iter().map(|feature| {
        let on = own::is_on(settings, feature.key);
        let key = feature.key;
        h_flex()
            .gap_3()
            .py_2()
            .border_b_1()
            .border_color(p.line)
            .child(
                Switch::new(SharedString::from(format!("own-{key}")))
                    .checked(on)
                    .accessibility_label(feature.name)
                    .on_click(move |&on, _, cx| Settings::change(cx, |s| own::switch(s, key, on))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(feature.name))
                    .child(div().text_sm().text_color(p.muted).child(feature.line)),
            )
            .when_some(feature.open.filter(|_| on), |row, open| {
                let state = state.clone();
                row.child(
                    Button::new(SharedString::from(format!("own-open-{key}")))
                        .small()
                        .label("Open")
                        .accessibility_label(SharedString::from(format!("Open {}", feature.name)))
                        .on_click(move |_, window, cx| open(&state, window, cx)),
                )
            })
    });
    v_flex()
        .pr_3()
        .pb_4()
        .child(
            div().pb_1().text_sm().text_color(p.muted).child(
                "Extras you can try. Each one is off until you turn it on, and turning it off puts things back.",
            ),
        )
        .children(rows)
}
