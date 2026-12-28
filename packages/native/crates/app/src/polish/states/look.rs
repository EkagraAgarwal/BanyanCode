//! One ladder for every control: at rest, under the pointer, pressed, chosen.

use gpui_kit::component::ThemeColor;
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Stateful, StyleRefinement};

use crate::paint::mix;
use crate::polish::Switch;
use crate::theme::Palette;

pub const LOOK: Switch = Switch {
    id: "clear-buttons",
    label: "Clearer buttons",
    hint: "Buttons and tabs answer the pointer in even steps, chosen ones are tinted, and red ones use your own red.",
};

/// Share of the text colour in the window colour, one step apart.
const HOVER: f32 = 0.14;
const PRESSED: f32 = 0.23;

/// The kit's button colours. Everything else of the theme stays as it is.
pub fn colors(c: &mut ThemeColor, p: &Palette) {
    let (hover, pressed) = (mix(p.bg, p.text, HOVER), mix(p.bg, p.text, PRESSED));
    (c.button_hover, c.button_secondary_hover, c.secondary_hover) = (hover, hover, hover);
    (c.button_active, c.button_secondary_active) = (pressed, pressed);
    // The kit halves this one under the pointer in dark mode, so it starts twice as far from the bars.
    c.accent = mix(p.bg, p.text, if p.dark { HOVER * 1.6 } else { HOVER * 0.8 });
    // Only what is chosen or held open wears this.
    c.secondary_active = mix(p.bg, p.lime, if p.dark { 0.26 } else { 0.18 });

    // Solid steps: a see-through button would show the bar behind it.
    (c.button_primary_hover, c.primary_hover) = (mix(p.accent, p.bg, 0.12), mix(p.accent, p.bg, 0.12));
    (c.button_primary_active, c.primary_active) = (mix(p.accent, p.bg, 0.24), mix(p.accent, p.bg, 0.24));

    let fill = |tone, share| mix(p.bg, tone, share);
    let ink = |tone| mix(tone, p.text, 0.3);
    c.danger_hover = mix(p.coral, p.bg, 0.12);
    c.danger_active = mix(p.coral, p.bg, 0.24);
    c.button_danger = fill(p.coral, 0.16);
    c.button_danger_hover = fill(p.coral, 0.25);
    c.button_danger_active = fill(p.coral, 0.34);
    c.button_danger_foreground = ink(p.coral);
    c.button_warning = fill(p.amber, 0.16);
    c.button_warning_hover = fill(p.amber, 0.25);
    c.button_warning_active = fill(p.amber, 0.34);
    c.button_warning_foreground = ink(p.amber);
}

/// What a closed stage tab adds under the pointer.
pub fn hovered(style: StyleRefinement, open: bool, p: Palette, cx: &App) -> StyleRefinement {
    if open || !LOOK.on(cx) { style } else { style.bg(mix(p.lifted, p.text, 0.08)) }
}

/// A control of our own while it is held down.
pub fn pressed(control: Stateful<Div>, p: Palette, cx: &App) -> Stateful<Div> {
    if !LOOK.on(cx) {
        return control;
    }
    control.active(|style| style.bg(mix(p.bg, p.text, PRESSED)).text_color(p.text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{SCHEMES, contrast};

    #[test]
    fn every_state_is_a_visible_step_and_stays_readable() {
        for (scheme, dark) in SCHEMES.iter().flat_map(|scheme| [(scheme, true), (scheme, false)]) {
            let (p, name) = (scheme.palette(dark), format!("{} dark {dark}", scheme.id));
            let mut c = ThemeColor::default();
            colors(&mut c, &p);
            for (a, b) in [
                (p.lifted, c.button_hover),
                (c.button_hover, c.button_active),
                (c.button_active, c.secondary_active),
                (c.button_primary_hover, c.button_primary_active),
                (c.button_danger, c.button_danger_hover),
                (c.button_danger_hover, c.button_danger_active),
            ] {
                assert!(contrast(a, b) > 1.04, "{name}: {}", contrast(a, b));
            }
            for (ink, fill) in [
                (p.text, c.button_active),
                (p.text, c.secondary_active),
                (p.bg, c.button_primary_hover),
                (c.button_danger_foreground, c.button_danger),
                (c.button_danger_foreground, c.button_danger_hover),
                (c.button_warning_foreground, c.button_warning_hover),
            ] {
                assert!(contrast(ink, fill) >= 4.5, "{name}: {}", contrast(ink, fill));
            }
        }
    }
}
