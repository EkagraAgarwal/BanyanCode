//! Optional polish. Every feature lives in its own file with its own switch, off until the user turns it on.

mod density;
mod icons;
mod motion;
mod notices;
mod numbers;
mod panels;
mod screens;
mod states;

pub use panels::*;

use gpui_kit::component::switch::Switch as Toggle;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, div};

use crate::settings::Settings;
use crate::theme::Palette;

/// One optional feature, listed in the settings and stored by its id.
pub struct Switch {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
}

impl Switch {
    pub fn on(&self, cx: &App) -> bool {
        Settings::get(cx).polish.contains(self.id)
    }

    pub fn set(&self, on: bool, cx: &mut App) {
        Settings::change(cx, |settings| {
            if on {
                settings.polish.insert(self.id.to_owned());
            } else {
                settings.polish.remove(self.id);
            }
        });
    }
}

const AREAS: [&[Switch]; 8] = [
    motion::SWITCHES,
    states::SWITCHES,
    screens::SWITCHES,
    icons::SWITCHES,
    density::SWITCHES,
    panels::SWITCHES,
    notices::SWITCHES,
    numbers::SWITCHES,
];

/// The switches as a block for a settings page.
pub fn switches(p: Palette, cx: &App) -> Div {
    let rows = AREAS.into_iter().flatten().map(|switch| {
        h_flex()
            .gap_3()
            .py_1()
            .child(
                Toggle::new(switch.id)
                    .checked(switch.on(cx))
                    .accessibility_label(switch.label)
                    .on_click(move |&on, _, cx| switch.set(on, cx)),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_sm().child(switch.label))
                    .child(div().text_sm().text_color(p.faint).child(switch.hint)),
            )
    });
    v_flex()
        .gap_2()
        .child(div().pt_2().text_sm().font_medium().child("Optional polish"))
        .child(div().text_sm().text_color(p.faint).child("Small extras. Each one works alone."))
        .children(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_switch_has_its_own_id() {
        let ids: Vec<_> = AREAS.into_iter().flatten().map(|switch| switch.id).collect();
        let unique: std::collections::BTreeSet<_> = ids.iter().collect();
        assert_eq!(ids.len(), unique.len());
    }

    #[test]
    fn switches_survive_the_settings_file() {
        let settings = Settings::parse(r#"{"polish":["one","from-a-later-version"]}"#, false);
        assert!(settings.polish.contains("one"));
        let saved = serde_json::to_string(&settings).unwrap_or_default();
        assert_eq!(Settings::parse(&saved, false).polish, settings.polish);
        assert!(Settings::default().polish.is_empty());
    }
}
