//! The type scale: a few named steps that follow the user's text size, each on a line that is a multiple of 4 px.

use gpui_kit::prelude::*;
use gpui_kit::{App, FontWeight, px, relative};

use crate::polish::Switch;
use crate::settings::Settings;

pub const SWITCH: Switch = Switch {
    id: "type-scale",
    label: "Even type scale",
    hint: "Text gets exactly the size you pick, on even lines. Without this, most text is an eighth smaller.",
};

/// What `text_sm` takes of the root size. Most of the app is written in it.
const BODY: f32 = 0.875;
const GRID: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Times, counts and other small print.
    Caption,
    Body,
    /// A name above body text.
    Strong,
    Title,
}

impl Step {
    /// The size when the user picked `body` pixels.
    fn size(self, body: f32) -> f32 {
        match self {
            Self::Caption => body * 6.0 / 7.0,
            Self::Body | Self::Strong => body,
            Self::Title => body * 8.0 / 7.0,
        }
    }

    fn weight(self) -> FontWeight {
        match self {
            Self::Caption | Self::Body => FontWeight::NORMAL,
            Self::Strong | Self::Title => FontWeight::MEDIUM,
        }
    }

    /// The nearest line to 1.4 times the size that is a multiple of 4 px.
    fn line(self, body: f32) -> f32 {
        (self.size(body) * 1.4 / GRID).round() * GRID
    }
}

fn picked(settings: &Settings) -> f32 {
    settings.font_size.clamp(11.0, 20.0)
}

/// The size all text and spacing is a share of. At a text size of 14 the scale makes it 16,
/// which puts every spacing step on a whole pixel: 4, 8, 12 and 16.
pub fn rem_size(settings: &Settings) -> f32 {
    if settings.polish.contains(SWITCH.id) { picked(settings) / BODY } else { picked(settings) }
}

/// Puts one text on a step of the scale. Does nothing while the scale is off.
pub fn even<E: Styled>(text: E, step: Step, cx: &App) -> E {
    if !SWITCH.on(cx) {
        return text;
    }
    let body = picked(Settings::get(cx));
    text.text_size(px(step.size(body))).font_weight(step.weight()).line_height(px(step.line(body)))
}

/// Gives everything inside the line height of body text.
pub fn even_lines<E: Styled>(root: E, cx: &App) -> E {
    if !SWITCH.on(cx) {
        return root;
    }
    let body = picked(Settings::get(cx));
    root.line_height(relative(Step::Body.line(body) / body))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Step; 4] = [Step::Caption, Step::Body, Step::Strong, Step::Title];

    fn settings(font_size: f32, on: bool) -> Settings {
        let mut settings = Settings { font_size, ..Settings::default() };
        if on {
            settings.polish.insert(SWITCH.id.into());
        }
        settings
    }

    #[test]
    fn body_text_is_the_size_the_user_picked() {
        for size in 22..=40 {
            let size = size as f32 / 2.0;
            assert!((rem_size(&settings(size, true)) * BODY - size).abs() < 0.001);
            assert_eq!(rem_size(&settings(size, false)), size);
        }
        assert_eq!(rem_size(&settings(14.0, true)), 16.0);
        assert_eq!(rem_size(&settings(90.0, false)), 20.0);
    }

    #[test]
    fn the_steps_match_the_sizes_the_views_ask_for() {
        let rem = rem_size(&settings(14.0, true));
        let sizes = ALL.map(|step| step.size(14.0));
        assert_eq!(sizes, [rem * 0.75, rem * 0.875, rem * 0.875, rem]);
        assert_eq!(ALL.map(|step| step.line(14.0)), [16.0, 20.0, 20.0, 24.0]);
    }

    #[test]
    fn lines_sit_on_the_grid_and_never_cut_letters() {
        for size in 22..=40 {
            let body = size as f32 / 2.0;
            for step in ALL {
                let (size, line) = (step.size(body), step.line(body));
                assert_eq!(line % GRID, 0.0);
                assert!((1.2..=1.65).contains(&(line / size)), "{step:?} at {body}: {line} for {size}");
            }
        }
    }
}
