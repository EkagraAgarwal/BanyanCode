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
use crate::views::{find, insight};

fn heading(text: &'static str, p: Palette) -> Div {
    div().pt_4().pb_1().text_sm().text_color(p.text).child(text)
}

fn row(p: Palette, switch: Switch, text: String) -> Div {
    h_flex()
        .gap_3()
        .py_2()
        .border_b_1()
        .border_color(p.line)
        .items_start()
        .child(switch)
        .child(div().flex_1().min_w_0().text_sm().child(text))
}

pub fn page(state: &Entity<AppState>, p: Palette, cx: &App) -> Div {
    let settings = Settings::get(cx);
    let all_insight = insight::LENSES.iter().all(|lens| settings.insight.contains(lens.id));
    let insight_rows = insight::LENSES.iter().map(|lens| {
        let id = lens.id;
        let on = settings.insight.contains(id);
        row(
            p,
            Switch::new(SharedString::from(format!("insight-{id}")))
                .checked(on)
                .accessibility_label(lens.name)
                .on_click(move |&on, _, cx| {
                    Settings::change(cx, |s| {
                        if on {
                            s.insight.insert(id.to_owned());
                        } else {
                            s.insight.remove(id);
                        }
                    })
                }),
            format!("{}. {}", lens.name, lens.about),
        )
    });
    let finding_rows = find::FEATURES.iter().map(|feature| {
        let id = feature.id;
        row(
            p,
            Switch::new(SharedString::from(format!("finding-{id}")))
                .checked(find::is_on(id, cx))
                .accessibility_label(feature.label)
                .on_click(move |&on, _, cx| {
                    Settings::change(cx, |s| {
                        if on {
                            s.finding.insert(id.to_owned());
                        } else {
                            s.finding.remove(id);
                        }
                    })
                }),
            format!("{}. {}", feature.label, feature.line),
        )
    });
    let own_rows = FEATURES.iter().map(|feature| {
        let on = own::is_on(settings, feature.key);
        let key = feature.key;
        let mut one = row(
            p,
            Switch::new(SharedString::from(format!("own-{key}")))
                .checked(on)
                .accessibility_label(feature.name)
                .on_click(move |&on, _, cx| Settings::change(cx, |s| own::switch(s, key, on))),
            format!("{}. {}", feature.name, feature.line),
        );
        if on && let Some(open) = feature.open {
            let state = state.clone();
            one = one.child(
                Button::new(SharedString::from(format!("own-open-{key}")))
                    .small()
                    .label("Open")
                    .accessibility_label(SharedString::from(format!("Open {}", feature.name)))
                    .on_click(move |_, window, cx| open(&state, window, cx)),
            );
        }
        one
    });
    v_flex()
        .pr_3()
        .pb_4()
        .child(
            div()
                .pb_1()
                .text_sm()
                .text_color(p.muted)
                .child("Everything here is off until you turn it on. Turning it off puts things back."),
        )
        .child(
            h_flex().justify_between().items_center().child(heading("Insight", p)).child(
                Button::new("insight-all")
                    .small()
                    .label(if all_insight { "Turn all off" } else { "Turn all on" })
                    .on_click(move |_, _, cx| {
                        Settings::change(cx, |s| {
                            for lens in insight::LENSES {
                                if all_insight {
                                    s.insight.remove(lens.id);
                                } else {
                                    s.insight.insert(lens.id.to_owned());
                                }
                            }
                        })
                    }),
            ),
        )
        .child(
            div()
                .text_sm()
                .text_color(p.muted)
                .child("Each lens you turn on is a tab on the Insight stage. They only read sessions."),
        )
        .children(insight_rows)
        .child(heading("Finding things", p))
        .children(finding_rows)
        .child(heading("Make it yours", p))
        .children(own_rows)
}
