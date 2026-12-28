//! Nudges a scheme's colours until every pair the app draws reaches the WCAG targets.
//! Hue and saturation stay; only the lightness moves, and only as far as it must.

use gpui_kit::Hsla;
use gpui_kit::component::highlighter::{HighlightTheme, HighlightThemeStyle};

use crate::paint::mix;
use crate::theme::{Palette, contrast, parse_hex, to_hex};

const TEXT: f32 = 4.5;
const SHAPE: f32 = 3.0;
/// Colours are rounded to eight bits on screen, so aim a little past the target.
const SPARE: f32 = 0.04;
/// How much of the active colour a selection may hold, tried in this order.
const SELECTION: [f32; 5] = [0.3, 0.26, 0.22, 0.18, 0.14];

/// The mended palette and how strong a selection may be on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Readable {
    pub palette: Palette,
    pub selection: f32,
}

/// Which way text lies from its background.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Lighter,
    Darker,
}

impl Side {
    fn end(self) -> Hsla {
        gpui_kit::hsla(0.0, 0.0, if self == Self::Lighter { 1.0 } else { 0.0 }, 1.0)
    }

    fn other(self) -> Self {
        if self == Self::Lighter { Self::Darker } else { Self::Lighter }
    }
}

/// The nearest lightness on the way to `side` that passes, or the end of the way.
fn nudge(color: Hsla, side: Side, passes: impl Fn(Hsla) -> bool) -> Hsla {
    if passes(color) {
        return color;
    }
    let (mut from, mut to) = (color.l, side.end().l);
    for _ in 0..14 {
        let middle = (from + to) * 0.5;
        if passes(Hsla { l: middle, ..color }) {
            to = middle;
        } else {
            from = middle;
        }
    }
    let found = Hsla { l: to, ..color };
    parse_hex(&to_hex(found)).unwrap_or(found)
}

fn against(backs: &[Hsla], least: f32) -> impl Fn(Hsla) -> bool + '_ {
    move |color| backs.iter().all(|back| contrast(color, *back) >= least)
}

/// Backgrounds of changed lines and changed words, as the kit's diff tints them.
fn changes(p: &Palette) -> [Hsla; 4] {
    let line = |tone: Hsla| mix(p.bg, tone, 0.12);
    let word = |tone: Hsla| mix(line(tone), tone, 0.3);
    [line(p.leaf), line(p.coral), word(p.leaf), word(p.coral)]
}

/// The folder plates of the code map, from near and from far.
fn plates(p: &Palette, border: Hsla) -> impl Iterator<Item = Hsla> + use<> {
    let bg = p.bg;
    [p.leaf, p.sky, p.violet, p.amber, p.bark, p.moss, p.accent, p.coral].into_iter().flat_map(move |hue| {
        let folder = mix(hue, border, 0.62);
        [mix(bg, folder, 0.16), mix(bg, folder, 0.5)]
    })
}

/// `room` is how far the backgrounds must stay from the far end of the text's side.
fn attempt(mut p: Palette, side: Side, room: f32) -> Option<Readable> {
    let (text, shape, end) = (TEXT + SPARE, SHAPE + SPARE, side.end());
    for back in [&mut p.bg, &mut p.raised, &mut p.lifted, &mut p.line, &mut p.added, &mut p.removed] {
        *back = nudge(*back, side.other(), |color| contrast(end, color) >= room);
    }
    let surfaces = [p.bg, p.raised, p.lifted];
    for tone in [
        &mut p.leaf,
        &mut p.lime,
        &mut p.moss,
        &mut p.sky,
        &mut p.sky_light,
        &mut p.violet,
        &mut p.amber,
        &mut p.coral,
        &mut p.bark,
    ] {
        *tone = nudge(*tone, side, against(&surfaces, text));
    }
    p.accent = nudge(p.accent, side, |color| {
        against(&surfaces, text)(color) && surfaces.iter().all(|back| contrast(p.bg, mix(*back, color, 0.78)) >= text)
    });
    let changes = changes(&p);
    // Names on the code map stand on plates tinted by the borders, so a border can also be too strong.
    let bright =
        nudge(p.line_strong, side.other(), |color| plates(&p, color).all(|plate| contrast(end, plate) >= text));
    p.line_strong = nudge(bright, side, against(&surfaces, shape));
    let quiet: Vec<_> = surfaces.into_iter().chain([changes[0], changes[1]]).collect();
    let named: Vec<_> = surfaces.into_iter().chain(plates(&p, p.line_strong)).collect();
    let loud: Vec<_> = surfaces.into_iter().chain([p.line, p.added, p.removed]).chain(changes).collect();
    p.faint = nudge(p.faint, side, against(&quiet, text));
    p.muted = nudge(p.muted, side, against(&named, text));
    p.text = nudge(p.text, side, against(&loud, text));
    let tones = [p.leaf, p.lime, p.moss, p.sky, p.sky_light, p.violet, p.amber, p.coral, p.bark, p.accent];
    let fits = against(&surfaces, SHAPE)(p.line_strong)
        && tones.into_iter().all(against(&surfaces, TEXT))
        && surfaces.iter().all(|back| contrast(p.bg, mix(*back, p.accent, 0.78)) >= TEXT)
        && against(&quiet, TEXT)(p.faint)
        && against(&named, TEXT)(p.muted)
        && against(&loud, TEXT)(p.text);
    let selection = SELECTION
        .into_iter()
        .find(|share| surfaces.iter().all(|back| contrast(p.text, mix(*back, p.lime, *share)) >= TEXT))?;
    fits.then_some(Readable { palette: p, selection })
}

pub fn readable(p: Palette) -> Readable {
    let white = contrast(Side::Lighter.end(), p.bg) >= contrast(Side::Darker.end(), p.bg);
    let best = if white { Side::Lighter } else { Side::Darker };
    let chosen = if contrast(p.text, p.bg) < TEXT {
        best
    } else if contrast(p.text, Side::Darker.end()) > contrast(p.bg, Side::Darker.end()) {
        Side::Lighter
    } else {
        Side::Darker
    };
    let rooms = || (0..42).map(|step| 4.7 * 1.036_f32.powi(step)).map(|room| room.min(20.9));
    // Backgrounds only move when no lightness of the text would do.
    rooms().find_map(|room| attempt(p, chosen, room)).unwrap_or(Readable { palette: p, selection: SELECTION[0] })
}

/// The kit's syntax colours, readable on every background code stands on.
pub fn syntax(theme: &HighlightTheme, p: &Palette) -> HighlightTheme {
    let side = if contrast(p.text, Side::Darker.end()) > contrast(p.bg, Side::Darker.end()) {
        Side::Lighter
    } else {
        Side::Darker
    };
    let backs: Vec<_> = [p.bg, p.raised, p.lifted].into_iter().chain(changes(p)).collect();
    let mut theme = theme.clone();
    let mended = serde_json::to_value(&theme.style).ok().and_then(|mut style| {
        for part in style.get_mut("syntax")?.as_object_mut()?.values_mut() {
            let Some(color) = part.get_mut("color") else { continue };
            let Ok(old) = serde_json::from_value::<Hsla>(color.clone()) else { continue };
            *color = serde_json::to_value(nudge(old, side, against(&backs, TEXT + SPARE))).ok()?;
        }
        serde_json::from_value::<HighlightThemeStyle>(style).ok()
    });
    if let Some(style) = mended {
        theme.style = style;
    }
    theme
}

#[cfg(test)]
mod tests {
    use banyan_scene::math::Rng;
    use gpui_kit::hsla;

    use super::*;
    use crate::contrast::{kit_syntax, pairs};
    use crate::settings::{CustomScheme, Settings};
    use crate::theme::{ROLES, SCHEMES, effective};

    fn check(before: Palette, name: &str) {
        let Readable { palette, selection } = readable(before);
        let code = syntax(&kit_syntax(before.dark), &palette);
        let failing: Vec<_> = pairs(&palette, selection, &code)
            .into_iter()
            .filter(|pair| pair.fails())
            .map(|pair| format!("{}: {:.2} of {}", pair.name, pair.ratio, pair.target))
            .collect();
        assert!(failing.is_empty(), "{name}: {failing:#?}");
        for (role, _) in ROLES {
            let (old, new) = (before.get(role).unwrap(), palette.get(role).unwrap());
            if old != new && old.s > 0.2 && (0.15..0.85).contains(&new.l) && (0.15..0.85).contains(&old.l) {
                let turn = (old.h - new.h).abs();
                assert!(turn.min(1.0 - turn) < 0.02, "{name}: {role} changed its hue");
                assert!((old.s - new.s).abs() < 0.05, "{name}: {role} changed its saturation");
            }
        }
    }

    #[test]
    fn every_built_in_scheme_passes() {
        for scheme in SCHEMES {
            for dark in [true, false] {
                check(scheme.palette(dark), &format!("{} dark={dark}", scheme.id));
            }
        }
    }

    #[test]
    fn built_in_backgrounds_and_text_stay() {
        for scheme in SCHEMES {
            for dark in [true, false] {
                let (before, after) = (scheme.palette(dark), readable(scheme.palette(dark)).palette);
                assert_eq!((before.bg, before.raised, before.lifted), (after.bg, after.raised, after.lifted));
                assert_eq!(before.text, after.text);
            }
        }
    }

    #[test]
    fn random_custom_schemes_pass() {
        let mut rng = Rng::from_text("custom schemes");
        for round in 0..60 {
            let mut colors = || {
                ROLES
                    .iter()
                    .map(|(role, _)| ((*role).to_owned(), to_hex(hsla(rng.unit(), rng.unit(), rng.unit(), 1.0))))
                    .collect()
            };
            let own = CustomScheme { name: "Mine".into(), dark: colors(), light: colors() };
            let mut settings = Settings::default();
            settings.custom_schemes.push(own);
            for dark in [true, false] {
                check(effective(&settings, "own:Mine", dark), &format!("round {round} dark={dark}"));
            }
        }
    }

    #[test]
    fn a_readable_scheme_is_left_alone() {
        let once = readable(SCHEMES[1].palette(false)).palette;
        assert_eq!(readable(once).palette, once);
    }
}

#[cfg(all(test, feature = "driver"))]
mod window_tests {
    use gpui_kit::component::{ActiveTheme, Theme};
    use gpui_kit::{Context, IntoElement, Render, TestAppContext, Window, div};

    use crate::settings::{Appearance, Settings};
    use crate::theme::{SCHEMES, contrast, install};

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn weakest(theme: &Theme) -> (f32, &'static str) {
        let c = &theme.colors;
        [
            ("text", c.foreground, c.background),
            ("hint", c.muted_foreground, c.background),
            ("hint in a menu", c.muted_foreground, c.popover),
            ("hint on a row", c.muted_foreground, c.muted),
            ("menu", c.popover_foreground, c.popover),
            ("selected menu row", c.accent_foreground, c.accent),
            ("main button", c.button_primary_foreground, c.button_primary),
            ("plain button", c.button_foreground, c.button),
            ("hovered plain button", c.button_foreground, c.button_hover),
            ("pressed plain button", c.button_foreground, c.button_active),
            ("dangerous button", c.button_danger_foreground, c.button_danger),
            ("hovered dangerous button", c.button_danger_foreground, c.button_danger_hover),
            ("pressed dangerous button", c.button_danger_foreground, c.button_danger_active),
            ("dangerous menu row", c.danger, c.popover),
            ("link", c.link, c.background),
            ("hovered link", c.link_hover, c.background),
            ("tab", c.tab_foreground, c.tab),
            ("table head", c.table_head_foreground, c.background),
            ("current tab", c.tab_active_foreground, c.tab_active),
        ]
        .into_iter()
        .map(|(name, fore, back)| (contrast(fore, back), name))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap_or_default()
    }

    #[gpui_kit::test]
    fn the_kit_gets_the_mended_colours(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Settings::default());
        });
        let window = cx.add_window(|_, _| Empty);
        for scheme in SCHEMES {
            for appearance in [Appearance::Dark, Appearance::Light] {
                let (ratio, name) = window
                    .update(cx, |_, window, cx| {
                        Settings::change(cx, |settings| {
                            settings.scheme = scheme.id.into();
                            settings.appearance = appearance;
                            settings.access.readable_colors = true;
                        });
                        install(window, cx);
                        weakest(cx.theme())
                    })
                    .expect("the window is open");
                assert!(ratio >= 4.5, "{} {appearance:?}: {name} has {ratio:.2}", scheme.id);
            }
        }
    }
}
