//! Trying a colour scheme that is not saved yet, keeping it, and a small picture of the app in
//! its colours. Shared by the scheme features.

use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Global, Hsla, Window, div, px};

use crate::own::tint::readable;
use crate::paint::mix;
use crate::settings::{Appearance, CustomScheme, Settings};
use crate::theme::{self, Corners, Palette, ROLES};

/// A scheme shown in the whole window, in one mode, until it is put back. It is never saved.
#[derive(Clone, Default, PartialEq)]
struct Trial(Option<(CustomScheme, bool)>);

impl Global for Trial {}

/// Shows a scheme in the whole window, or puts the user's own back.
pub fn show(scheme: Option<(CustomScheme, bool)>, window: &mut Window, cx: &mut App) {
    let next = Trial(scheme);
    if *cx.default_global::<Trial>() == next {
        return;
    }
    cx.set_global(next);
    theme::install(window, cx);
}

/// The user's settings with the scheme on trial laid over them.
pub fn over(cx: &App) -> Settings {
    let mut settings = Settings::get(cx).clone();
    if let Some((scheme, dark)) = cx.try_global::<Trial>().and_then(|trial| trial.0.clone()) {
        settings.appearance = if dark { Appearance::Dark } else { Appearance::Light };
        settings.scheme = scheme.id();
        settings.custom_schemes = vec![scheme];
        settings.dark_colors.clear();
        settings.light_colors.clear();
    }
    settings
}

/// Works out every role from ten colours: window, text, main action, edits, active, reading, web,
/// attention, error and commands. `strong` is for high contrast, and `tint` says how much of
/// the edit and error colours is in added and removed lines.
pub fn derive(colors: [Hsla; 10], dark: bool, strong: bool, tint: (f32, f32)) -> Palette {
    let [bg, text, accent, leaf, lime, sky, violet, amber, coral, bark] = colors;
    let pick = |normal: f32, high: f32| if strong { high } else { normal };
    let lifted = mix(bg, text, pick(0.075, 0.13));
    let (small, mark) = (pick(4.5, 7.0), pick(3.0, 4.5));
    Palette {
        dark,
        corners: Corners::default(),
        bg,
        raised: mix(bg, text, pick(0.035, 0.06)),
        lifted,
        line: mix(bg, text, pick(0.11, 0.3)),
        line_strong: mix(bg, text, pick(0.19, if dark { 0.45 } else { 0.55 })),
        text,
        muted: readable(mix(text, bg, pick(0.2, 0.1)), &[lifted], small),
        faint: readable(mix(text, bg, if dark { 0.38 } else { 0.32 }), &[lifted], small),
        accent,
        leaf,
        lime,
        moss: readable(mix(leaf, bg, if dark { 0.42 } else { 0.12 }), &[lifted], mark),
        sky,
        sky_light: mix(sky, text, 0.3),
        violet,
        amber,
        coral,
        bark,
        wood: mix(bark, bg, if dark { 0.3 } else { 0.0 }),
        foliage: mix(leaf, bg, if dark { 0.42 } else { 0.25 }),
        grass: mix(leaf, bg, 0.52),
        soil: mix(bark, bg, if dark { 0.55 } else { 0.2 }),
        added: mix(bg, leaf, tint.0),
        removed: mix(bg, coral, tint.1),
    }
}

/// Every role of both modes as a scheme the rest of the app understands.
pub fn scheme(name: &str, dark: &Palette, light: &Palette) -> CustomScheme {
    let colors = |palette: &Palette| {
        ROLES.iter().filter_map(|(role, _)| Some(((*role).to_owned(), theme::to_hex(palette.get(role)?)))).collect()
    };
    CustomScheme { name: name.to_owned(), dark: colors(dark), light: colors(light) }
}

/// A name nobody uses yet: "Clay pot", then "Clay pot 2".
pub fn free_name(wanted: &str, existing: &[CustomScheme]) -> String {
    let taken = |name: &str| existing.iter().any(|own| own.name == name);
    std::iter::once(wanted.to_owned())
        .chain((2..).map(|n| format!("{wanted} {n}")))
        .find(|name| !taken(name))
        .unwrap_or_else(|| wanted.to_owned())
}

/// Adds a scheme to the user's own and selects it. One that is there already is only selected.
/// Edited colours would cover the new scheme, so they move into a scheme of their own, whose
/// name is returned.
pub fn keep(settings: &mut Settings, mut scheme: CustomScheme) -> Option<String> {
    let edited = !settings.dark_colors.is_empty() || !settings.light_colors.is_empty();
    let saved = edited.then(|| {
        let own = theme::snapshot(settings, &free_name("My edits", &settings.custom_schemes));
        settings.dark_colors.clear();
        settings.light_colors.clear();
        settings.custom_schemes.push(own.clone());
        own.name
    });
    let same = |own: &&CustomScheme| own.name == scheme.name && own.dark == scheme.dark && own.light == scheme.light;
    if let Some(own) = settings.custom_schemes.iter().find(same) {
        settings.scheme = own.id();
        return saved;
    }
    scheme.name = free_name(&scheme.name, &settings.custom_schemes);
    settings.scheme = scheme.id();
    settings.custom_schemes.push(scheme);
    saved
}

/// The app in miniature: a session list with status dots, a change with its lines, and a button.
pub fn sample(p: Palette, height: f32, cx: &App) -> Div {
    let dot = |color: Hsla| div().size(px(7.)).flex_none().rounded_full().bg(color);
    let session = |name: &'static str, color: Hsla, chosen: bool| {
        h_flex()
            .gap(px(5.))
            .px(px(5.))
            .py(px(2.))
            .rounded(p.corners.small)
            .when(chosen, |row| row.bg(p.lifted))
            .text_color(if chosen { p.text } else { p.muted })
            .child(dot(color))
            .child(div().min_w_0().truncate().child(name))
    };
    let code = |sign: &'static str, line: &'static str, color: Hsla, back: Hsla| {
        h_flex()
            .gap(px(5.))
            .px(px(5.))
            .bg(back)
            .child(div().flex_none().text_color(color).child(sign))
            .child(div().min_w_0().truncate().child(line))
    };
    let step = |verb: &'static str, what: &'static str, color: Hsla| {
        h_flex()
            .gap(px(4.))
            .child(div().flex_none().text_color(color).child(verb))
            .child(div().min_w_0().truncate().text_color(p.muted).child(what))
    };
    h_flex()
        .items_stretch()
        .h(px(height))
        .overflow_hidden()
        .rounded(p.corners.normal)
        .border_1()
        .border_color(p.line_strong)
        .bg(p.bg)
        .text_color(p.text)
        .text_size(px(10.))
        .line_height(px(14.))
        .child(
            v_flex()
                .w(px(78.))
                .flex_none()
                .gap(px(2.))
                .p(px(5.))
                .bg(p.raised)
                .border_r_1()
                .border_color(p.line)
                .child(session("Sign in", p.lime, true))
                .child(session("Search", p.amber, false))
                .child(session("Export", p.coral, false))
                .child(session("Docs", p.moss, false))
                .child(div().flex_1())
                .child(div().px(px(5.)).text_color(p.faint).child("4 sessions")),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .p(px(7.))
                .child(div().truncate().child("Fix the sign in loop"))
                .child(step("Read", "session.ts", p.sky))
                .child(step("Looked up", "cookie rules", p.violet))
                .child(
                    v_flex()
                        .rounded(p.corners.small)
                        .overflow_hidden()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(9.))
                        .line_height(px(14.))
                        .child(code("-", "return home()", p.coral, p.removed))
                        .child(code("+", "return next(url)", p.leaf, p.added)),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .justify_between()
                        .child(div().text_color(p.faint).child("12s"))
                        .child(div().px(px(7.)).rounded(p.corners.small).bg(p.accent).text_color(p.bg).child("Send")),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::SCHEMES;

    #[test]
    fn keeping_a_scheme_selects_it_once_and_never_loses_edits() {
        let mut settings = Settings::default();
        let tide = scheme("Waves", &SCHEMES[2].palette(true), &SCHEMES[2].palette(false));
        assert_eq!(keep(&mut settings, tide.clone()), None);
        assert_eq!(keep(&mut settings, tide.clone()), None);
        assert_eq!((settings.custom_schemes.len(), settings.scheme.as_str()), (1, "own:Waves"));
        assert_eq!(theme::scheme_palette(&settings, "own:Waves", true).leaf, tide_leaf());

        settings.dark_colors.insert("accent".into(), "#123456".into());
        let other = scheme("Waves", &SCHEMES[3].palette(true), &SCHEMES[3].palette(false));
        assert_eq!(keep(&mut settings, other).as_deref(), Some("My edits"));
        assert_eq!(settings.scheme, "own:Waves 2");
        assert!(settings.dark_colors.is_empty());
        assert_eq!(settings.custom_schemes[1].dark["accent"], "#123456");
    }

    fn tide_leaf() -> Hsla {
        let hex = theme::to_hex(SCHEMES[2].palette(true).leaf);
        theme::parse_hex(&hex).unwrap()
    }

    #[test]
    fn a_free_name_counts_up() {
        let own = |name: &str| CustomScheme { name: name.into(), ..Default::default() };
        assert_eq!(free_name("Clay", &[]), "Clay");
        assert_eq!(free_name("Clay", &[own("Clay"), own("Clay 2")]), "Clay 3");
    }
}
