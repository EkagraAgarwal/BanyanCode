//! The window's own bars: how tall they are in each density, and at each text size.

use gpui_kit::component::{ActiveTheme, Size};
use gpui_kit::{App, Rems, rems};

use crate::polish::Switch;
use crate::settings::{Density, Settings};

pub const SWITCH: Switch = Switch {
    id: "density-bars",
    label: "Density for the whole window",
    hint: "Compact and Roomy also change the title bar, tabs, sessions list and time bar. They grow with the text too.",
};

/// The text size the fixed heights were drawn for.
const TEXT: f32 = 14.0;

/// Heights and widths in pixels. Paddings are in rems, like the ones they replace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bars {
    pub title: f32,
    /// The row around the tabs.
    pub stage: f32,
    pub tab: f32,
    pub time: f32,
    pub sessions: f32,
    pub gap: Rems,
    pub tab_pad: Rems,
    pub buttons: Size,
}

const COMFORTABLE: Bars = Bars {
    title: 44.0,
    stage: 48.0,
    tab: 30.0,
    time: 116.0,
    sessions: 250.0,
    gap: rems(0.75),
    tab_pad: rems(0.75),
    buttons: Size::Small,
};

impl Bars {
    pub fn of(cx: &App) -> Self {
        if SWITCH.on(cx) { Self::sized(Settings::get(cx).density, cx.theme().font_size.into()) } else { COMFORTABLE }
    }

    /// `rem` is the size of the largest text in the bars.
    fn sized(density: Density, rem: f32) -> Self {
        let bars = match density {
            Density::Compact => Bars {
                title: 36.0,
                stage: 38.0,
                tab: 24.0,
                time: 100.0,
                sessions: 224.0,
                gap: rems(0.5),
                tab_pad: rems(0.625),
                ..COMFORTABLE
            },
            Density::Comfortable => COMFORTABLE,
            Density::Roomy => Bars {
                title: 52.0,
                stage: 60.0,
                tab: 36.0,
                time: 132.0,
                sessions: 284.0,
                gap: rems(1.0),
                tab_pad: rems(1.0),
                buttons: Size::Medium,
            },
        };
        let larger = (rem / TEXT).max(1.0);
        // Even heights keep one line of text and an icon centred on whole pixels.
        let grown = |size: f32| (size * larger / 2.0).round() * 2.0;
        Bars {
            title: grown(bars.title),
            stage: grown(bars.stage),
            tab: grown(bars.tab),
            time: grown(bars.time),
            sessions: grown(bars.sessions),
            ..bars
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comfortable_at_the_default_text_size_is_what_the_app_always_had() {
        assert_eq!(Bars::sized(Density::Comfortable, 14.0), COMFORTABLE);
        assert_eq!(Bars::sized(Density::Comfortable, 11.0), COMFORTABLE);
    }

    #[test]
    fn each_density_is_taller_than_the_one_before() {
        let all = Density::ALL.map(|(density, _)| Bars::sized(density, 14.0));
        for pair in all.windows(2) {
            let heights = |bars: &Bars| [bars.title, bars.stage, bars.tab, bars.time, bars.sessions];
            assert!(heights(&pair[0]).iter().zip(heights(&pair[1])).all(|(less, more)| *less < more));
        }
    }

    #[test]
    fn nothing_in_a_bar_is_cut_off_at_any_text_size() {
        for (density, name) in Density::ALL {
            for rem in 11..=23 {
                let rem = rem as f32;
                let bars = Bars::sized(density, rem);
                let line = (rem * 0.875 * 1.62).round();
                let button = rem * if bars.buttons == Size::Medium { 2.0 } else { 1.5 };
                assert!(bars.tab >= line, "{name} tab at {rem}");
                // The tabs sit in a frame with 3 px of padding and a 1 px border.
                assert!(bars.stage >= bars.tab + 8.0, "{name} tab row at {rem}");
                assert!(bars.title > button + 4.0, "{name} title bar at {rem}");
            }
        }
    }
}
