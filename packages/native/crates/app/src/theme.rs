//! Colours by role, and how they map onto the component kit's theme.

use std::collections::BTreeMap;
use std::sync::Arc;

use banyan_client::{RunState, ToolKind};
use gpui_kit::component::{Theme, ThemeMode, ThemeTokens};
use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Global, Hsla, Pixels, Rgba, Role, SharedString, TestSupportExt, Window, div, px, rgb};

use crate::settings::{Appearance, CustomScheme, Settings};

/// Declares the palette once, so settings can list and edit every role by name.
macro_rules! palette {
    ($($(#[$doc:meta])* $role:ident: $label:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            pub dark: bool,
            /// Corner sizes from the radius setting. Not a colour role.
            pub corners: Corners,
            $($(#[$doc])* pub $role: Hsla,)*
        }

        /// Every role a user can recolour: its key in the settings file and its label.
        pub const ROLES: &[(&str, &str)] = &[$((stringify!($role), $label)),*];

        impl Palette {
            pub fn get(&self, role: &str) -> Option<Hsla> {
                match role {
                    $(stringify!($role) => Some(self.$role),)*
                    _ => None,
                }
            }

            pub fn set(&mut self, role: &str, color: Hsla) {
                match role {
                    $(stringify!($role) => self.$role = color,)*
                    _ => {}
                }
            }
        }
    };
}

palette! {
    /// The window itself. Always solid: mix and fade towards this one.
    bg: "Window",
    /// Bars, cards and menus.
    raised: "Panels",
    /// Hovered or selected rows, inputs and chips.
    lifted: "Selected rows",
    line: "Thin lines",
    line_strong: "Borders",
    text: "Text",
    muted: "Secondary text",
    faint: "Hints",
    /// The main button.
    accent: "Main action",
    /// Edits and success.
    leaf: "Edits",
    /// What is happening now: selection, playhead, working agents.
    lime: "Active now",
    moss: "Finished",
    sky: "Reading",
    sky_light: "Searching",
    violet: "Web",
    amber: "Needs you",
    coral: "Errors",
    bark: "Commands",
    wood: "Wood",
    foliage: "Leaves",
    grass: "Grass",
    soil: "Soil",
    added: "Added lines",
    removed: "Removed lines",
}

/// Corner sizes, all from the one radius setting. At 0 every size is square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners {
    pub small: Pixels,
    pub normal: Pixels,
    pub large: Pixels,
}

impl Corners {
    pub fn from_setting(radius: f32) -> Self {
        let base = radius.clamp(0.0, 16.0);
        Self { small: px(base * 0.5), normal: px(base), large: px(base * 1.5) }
    }
}

impl Default for Corners {
    fn default() -> Self {
        Self::from_setting(4.0)
    }
}

type ToggleClick = Arc<dyn Fn(bool, &mut Window, &mut App) + 'static>;

/// A square-cornered switch. The kit switch turns into a pill at radius 4 and up, so our own
/// track takes its corners from the setting too. The callback gets the next checked value.
pub fn toggle(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    p: Palette,
    on_click: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_click: ToggleClick = Arc::new(on_click);
    let key_click = on_click.clone();
    let thumb =
        div().size(px(14.)).rounded(p.corners.small).flex_none().bg(p.bg).when(checked, |thumb| thumb.ml_auto());
    div()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(checked)
        .tab_index(0)
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded(p.corners.normal)
        .border_1()
        .border_color(p.line_strong)
        .bg(if checked { p.accent } else { p.line_strong })
        .when(disabled, |toggle| toggle.opacity(0.45).cursor_not_allowed())
        .when(!disabled, |toggle| toggle.cursor_pointer().focus_visible(|toggle| toggle.border_color(p.lime)))
        .child(thumb)
        .when(!disabled, |toggle| {
            toggle.on_click(move |_, window, cx| on_click(!checked, window, cx)).on_key_down(
                move |event, window, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == " " {
                        key_click(!checked, window, cx);
                    }
                },
            )
        })
}

/// A built-in colour scheme: ten colours each for dark and light, the rest derived.
/// Order: window, text, main action, edits, active, reading, web, attention, error, wood.
pub struct Scheme {
    pub id: &'static str,
    pub name: &'static str,
    dark: [u32; 10],
    light: [u32; 10],
}

pub const SCHEMES: &[Scheme] = &[
    Scheme {
        id: "neutral",
        name: "Neutral",
        dark: [0x181818, 0xececec, 0xececec, 0x7cc38a, 0x7ab0ff, 0x8fb8cc, 0xb3a0e0, 0xe0b15c, 0xec8075, 0xb5a08a],
        light: [0xffffff, 0x1a1a1a, 0x1a1a1a, 0x2c7a45, 0x1f66d0, 0x2f6b85, 0x6a4bb5, 0x8a5b10, 0xb03a30, 0x9a8469],
    },
    Scheme {
        id: "banyan",
        name: "Banyan",
        dark: [0x0a0e0b, 0xdce5d8, 0x7fd68a, 0x7fd68a, 0xc8f27c, 0x8cc4e8, 0xb9a2e8, 0xe8b15a, 0xee8478, 0xc4a078],
        light: [0xf7f6f0, 0x1e2a22, 0x2f7a44, 0x2f7a44, 0x4f7a1c, 0x24618c, 0x6b4bb8, 0x8a5a12, 0xa83f35, 0xa98257],
    },
    Scheme {
        id: "tide",
        name: "Tide",
        dark: [0x0a1016, 0xdbe6ee, 0x5fc7c0, 0x5fc7c0, 0x8be9fd, 0x7fb4f5, 0xb8a4f0, 0xf0b866, 0xf08a86, 0xa99a86],
        light: [0xf3f7f9, 0x17242d, 0x0f6f76, 0x0f6f76, 0x0b6a94, 0x2a5db0, 0x6a4fb5, 0x87590f, 0xa93c3c, 0x8f7d68],
    },
    Scheme {
        id: "blossom",
        name: "Blossom",
        dark: [0x140e13, 0xf0e2ea, 0xf29bbd, 0xf29bbd, 0xffc2d6, 0x9cc0f0, 0xc9a6f2, 0xf2bd6d, 0xff8f80, 0xb98d7f],
        light: [0xfcf5f7, 0x2e1c26, 0xa8396b, 0xa8396b, 0xb03a62, 0x2f5f9e, 0x7a48b0, 0x8a5a10, 0xb03a2c, 0x9c7468],
    },
    Scheme {
        id: "autumn",
        name: "Autumn",
        dark: [0x13100c, 0xece2d4, 0xe59a55, 0xe59a55, 0xffcf6b, 0x8db9cf, 0xc3a0d8, 0xf0c04f, 0xe9776a, 0xb58a63],
        light: [0xf9f5ee, 0x2b2118, 0x9a4f12, 0x9a4f12, 0x8a5b00, 0x2c627c, 0x74479a, 0x855c00, 0xa53a2e, 0x96704d],
    },
    Scheme {
        id: "dusk",
        name: "Dusk",
        dark: [0x100f18, 0xe3e1f0, 0x9d95f5, 0x9d95f5, 0xcfc6ff, 0x86b8f2, 0xd69bea, 0xeab566, 0xf08793, 0x9c8fa8],
        light: [0xf6f5fb, 0x211f33, 0x5046b8, 0x5046b8, 0x5a3fc0, 0x2b5fa6, 0x8a3fa6, 0x855a12, 0xa93a4c, 0x7f7290],
    },
    Scheme {
        id: "contrast",
        name: "High contrast",
        dark: [0x000000, 0xffffff, 0xffffff, 0x6dff8b, 0xe6ff3d, 0x7cc8ff, 0xd3b2ff, 0xffc64a, 0xff8a7a, 0xe0b27c],
        light: [0xffffff, 0x000000, 0x000000, 0x006622, 0x3c5c00, 0x00427a, 0x4b1f99, 0x6b4200, 0x8f1409, 0x6e4a22],
    },
];

fn mix(from: Hsla, to: Hsla, share: f32) -> Hsla {
    let (a, b) = (from.to_rgb(), to.to_rgb());
    let blend = |a: f32, b: f32| a + (b - a) * share;
    Rgba { r: blend(a.r, b.r), g: blend(a.g, b.g), b: blend(a.b, b.b), a: 1.0 }.into()
}

impl Scheme {
    pub fn find(id: &str) -> &'static Scheme {
        SCHEMES.iter().find(|scheme| scheme.id == id).unwrap_or(&SCHEMES[0])
    }

    pub fn palette(&self, dark: bool) -> Palette {
        Palette::from_seeds(if dark { self.dark } else { self.light }, dark)
    }
}

impl Palette {
    /// Mixes every other colour from the ten of a [`Scheme`], in the same order.
    pub fn from_seeds(seeds: [u32; 10], dark: bool) -> Self {
        let [bg, text, accent, leaf, lime, sky, violet, amber, coral, bark] = seeds.map(|hex| Hsla::from(rgb(hex)));
        Self {
            dark,
            corners: Corners::default(),
            bg,
            raised: mix(bg, text, 0.035),
            lifted: mix(bg, text, 0.075),
            line: mix(bg, text, 0.11),
            line_strong: mix(bg, text, 0.19),
            text,
            muted: mix(text, bg, 0.2),
            faint: mix(text, bg, if dark { 0.38 } else { 0.32 }),
            accent,
            leaf,
            lime,
            moss: mix(leaf, bg, if dark { 0.42 } else { 0.12 }),
            sky,
            sky_light: mix(sky, text, 0.3),
            violet,
            amber,
            coral,
            bark: if dark { bark } else { mix(bark, text, 0.35) },
            wood: mix(bark, bg, if dark { 0.3 } else { 0.0 }),
            foliage: mix(leaf, bg, if dark { 0.42 } else { 0.25 }),
            grass: mix(leaf, bg, 0.52),
            soil: mix(bark, bg, if dark { 0.55 } else { 0.2 }),
            added: mix(bg, leaf, 0.16),
            removed: mix(bg, coral, 0.18),
        }
    }

    pub fn of(cx: &App) -> Self {
        cx.try_global::<Active>().map_or_else(|| SCHEMES[0].palette(true), |active| active.0)
    }

    /// A surface colour that lets the window backdrop through when the user wants that.
    pub fn sheer(color: Hsla, cx: &App) -> Hsla {
        color.opacity(Settings::get(cx).window.surface_opacity())
    }

    pub fn tool(&self, kind: ToolKind) -> Hsla {
        match kind {
            ToolKind::Read => self.sky,
            ToolKind::Search => self.sky_light,
            ToolKind::Edit => self.leaf,
            ToolKind::Shell => self.bark,
            ToolKind::Verify => self.lime,
            ToolKind::Web => self.violet,
            ToolKind::Agent => self.moss,
            ToolKind::Other => self.muted,
        }
    }

    pub fn run(&self, run: RunState) -> Hsla {
        match run {
            RunState::Thinking | RunState::Writing | RunState::Working => self.lime,
            RunState::Retrying => self.amber,
            RunState::Failed => self.coral,
            RunState::Interrupted => self.faint,
            RunState::Idle => self.moss,
        }
    }
}

/// The palette in use, worked out once per change instead of on every paint.
struct Active(Palette);

impl Global for Active {}

/// `#rrggbb` as typed by a user, or nothing when it is not a colour.
pub fn parse_hex(text: &str) -> Option<Hsla> {
    let digits = text.trim().trim_start_matches('#');
    // `from_str_radix` would also take a leading plus.
    (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
        .map(|hex| rgb(hex).into())
}

pub fn to_hex(color: Hsla) -> String {
    let color = color.to_rgb();
    let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(color.r), byte(color.g), byte(color.b))
}

/// A scheme's colours for one mode, without the user's per-role edits. Unknown ids give the default.
pub fn scheme_palette(settings: &Settings, id: &str, dark: bool) -> Palette {
    let Some(own) = settings.custom_schemes.iter().find(|own| own.id() == id) else {
        return Scheme::find(id).palette(dark);
    };
    painted(SCHEMES[0].palette(dark), if dark { &own.dark } else { &own.light })
}

/// What the app shows: the scheme with the user's edits for this mode on top.
pub fn effective(settings: &Settings, id: &str, dark: bool) -> Palette {
    painted(scheme_palette(settings, id, dark), settings.overrides(dark))
}

fn painted(mut palette: Palette, colors: &BTreeMap<String, String>) -> Palette {
    for (role, hex) in colors {
        if let Some(color) = parse_hex(hex) {
            palette.set(role, color);
        }
    }
    palette
}

/// The current colours of both modes under a new name.
pub fn snapshot(settings: &Settings, name: &str) -> CustomScheme {
    let colors = |dark: bool| {
        let palette = effective(settings, &settings.scheme, dark);
        ROLES.iter().filter_map(|(role, _)| Some(((*role).to_owned(), to_hex(palette.get(role)?)))).collect()
    };
    CustomScheme { name: name.to_owned(), dark: colors(true), light: colors(false) }
}

/// WCAG contrast between two solid colours, from 1 to 21.
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let luminance = |color: Hsla| {
        let color = color.to_rgb();
        let linear = |part: f32| if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// How much red a red button takes on under the mouse, with its red label still readable.
const DANGER_HOVER: f32 = 0.14;

/// A scheme being tried out. It is shown but never saved.
#[derive(Default)]
struct Preview(Option<String>);

impl Global for Preview {}

pub fn preview(scheme: Option<String>, window: &mut Window, cx: &mut App) {
    if cx.default_global::<Preview>().0 == scheme {
        return;
    }
    cx.set_global(Preview(scheme));
    install(window, cx);
}

/// The kit's own fonts, so "System font" can be chosen again after another one.
#[derive(Clone)]
struct KitFonts(SharedString, SharedString);

impl Global for KitFonts {}

/// Applies the user's colours and window effect to the window and every kit component.
pub fn install(window: &mut Window, cx: &mut App) {
    let settings = crate::own::trial::over(cx);
    window.set_background_appearance(settings.window.backdrop.into());
    let mode = match settings.appearance {
        Appearance::System => ThemeMode::from(window.appearance()),
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    };
    let scheme = cx.try_global::<Preview>().and_then(|preview| preview.0.clone()).unwrap_or(settings.scheme.clone());
    let mut p = effective(&settings, &scheme, mode.is_dark());
    p.corners = Corners::from_setting(settings.radius);
    if !cx.has_global::<KitFonts>() {
        let theme = Theme::global(cx);
        cx.set_global(KitFonts(theme.font_family.clone(), theme.mono_font_family.clone()));
    }
    let fonts = cx.global::<KitFonts>().clone();
    let family = |chosen: &str, kit: SharedString| if chosen.is_empty() { kit } else { chosen.to_owned().into() };
    cx.set_global(Active(p));
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.font_size = px(settings.font_size.clamp(11.0, 20.0));
        theme.mono_font_size = px(settings.code_font_size.clamp(10.0, 20.0));
        theme.font_family = family(&settings.font, fonts.0.clone());
        theme.mono_font_family = family(&settings.code_font, fonts.1.clone());
        theme.radius = px(settings.radius.clamp(0.0, 16.0));
        theme.radius_lg = px(settings.radius.clamp(0.0, 16.0) * 1.5);
        theme.shadow = false;
        let c = &mut theme.colors;
        c.background = p.bg;
        c.foreground = p.text;
        c.border = p.line_strong;
        c.input = p.line_strong;
        c.ring = p.lime;
        c.caret = p.text;
        c.selection = p.lime.opacity(0.3);
        c.muted = p.lifted;
        c.muted_foreground = p.faint;
        c.accent = p.lifted;
        c.accent_foreground = p.text;
        c.popover = p.raised;
        c.popover_foreground = p.text;
        c.primary = p.accent;
        c.primary_hover = p.accent.opacity(0.88);
        c.primary_active = p.accent.opacity(0.78);
        c.primary_foreground = p.bg;
        c.button_primary = p.accent;
        c.button_primary_hover = p.accent.opacity(0.88);
        c.button_primary_active = p.accent.opacity(0.78);
        c.button_primary_foreground = p.bg;
        c.secondary = p.lifted;
        c.secondary_hover = p.line;
        c.secondary_active = p.line_strong;
        c.secondary_foreground = p.text;
        c.button = p.lifted;
        c.button_hover = p.line;
        c.button_active = p.line_strong;
        c.button_foreground = p.text;
        c.button_secondary = p.lifted;
        c.button_secondary_hover = p.line;
        c.button_secondary_active = p.line_strong;
        c.button_secondary_foreground = p.text;
        c.danger = p.coral;
        c.danger_foreground = p.bg;
        c.button_danger = p.coral.opacity(0.1);
        c.button_danger_hover = p.coral.opacity(DANGER_HOVER);
        c.button_danger_active = p.coral.opacity(0.2);
        c.button_danger_foreground = p.coral;
        c.success = p.leaf;
        c.warning = p.amber;
        c.info = p.sky;
        c.link = p.sky;
        c.link_hover = p.sky_light;
        c.list = p.bg;
        c.list_hover = p.raised;
        c.list_active = p.lifted;
        c.list_active_border = p.line_strong;
        c.title_bar = p.raised;
        c.title_bar_border = p.line;
        c.status_bar = p.raised;
        c.status_bar_border = p.line;
        c.sidebar = p.raised;
        c.sidebar_border = p.line;
        c.sidebar_foreground = p.text;
        c.tab_bar = p.raised;
        c.tab = p.raised;
        c.tab_active = p.bg;
        c.tab_foreground = p.muted;
        c.tab_active_foreground = p.text;
        c.switch = p.line_strong;
        c.progress_bar = p.accent;
        c.skeleton = p.lifted;
        c.scrollbar_thumb = p.line_strong;
        c.scrollbar_thumb_hover = p.faint;
        c.window_border = p.line;
        c.drag_border = p.lime;
        // Dialogs and a few other parts read this second copy.
        theme.tokens = ThemeTokens::from(&theme.colors);
    });
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_rejects_junk() {
        assert_eq!(parse_hex(" #1A2b3c ").map(to_hex).as_deref(), Some("#1a2b3c"));
        assert_eq!(parse_hex("ffffff").map(to_hex).as_deref(), Some("#ffffff"));
        for junk in ["", "#fff", "#gggggg", "+12345", "#1234567", "rgb(0,0,0)"] {
            assert!(parse_hex(junk).is_none(), "{junk}");
        }
    }

    #[test]
    fn contrast_matches_the_standard() {
        let (black, white) = (parse_hex("#000000").unwrap(), parse_hex("#ffffff").unwrap());
        assert!((contrast(black, white) - 21.0).abs() < 0.01);
        assert!((contrast(white, white) - 1.0).abs() < 0.01);
        for scheme in SCHEMES {
            for dark in [true, false] {
                let palette = scheme.palette(dark);
                assert!(contrast(palette.text, palette.bg) >= 4.5, "{}", scheme.id);
                let button = mix(palette.bg, palette.coral, DANGER_HOVER);
                assert!(contrast(palette.coral, button) >= 4.5, "{}", scheme.id);
                assert!(contrast(palette.leaf, palette.raised) >= 4.5, "{}", scheme.id);
            }
        }
    }

    #[test]
    fn edits_sit_on_top_of_saved_and_built_in_schemes() {
        let mut settings = Settings::default();
        settings.dark_colors.insert("accent".into(), "#112233".into());
        settings.dark_colors.insert("no_such_role".into(), "#112233".into());
        let edited = effective(&settings, "neutral", true);
        assert_eq!(to_hex(edited.accent), "#112233");
        assert_eq!(effective(&settings, "neutral", false), SCHEMES[0].palette(false));

        settings.custom_schemes.push(snapshot(&settings, "Mine"));
        settings.dark_colors.clear();
        assert_eq!(to_hex(effective(&settings, "own:Mine", true).accent), "#112233");
        assert_eq!(effective(&settings, "own:Gone", true), SCHEMES[0].palette(true));
    }

    #[test]
    fn corners_follow_the_setting_and_zero_is_square() {
        let square = Corners::from_setting(0.0);
        assert_eq!((square.small, square.normal, square.large), (px(0.0), px(0.0), px(0.0)));
        let default = Corners::from_setting(4.0);
        assert_eq!((default.small, default.normal, default.large), (px(2.0), px(4.0), px(6.0)));
        for radius in [1.0, 4.0, 8.0, 16.0, 40.0] {
            let corners = Corners::from_setting(radius);
            let base = radius.min(16.0);
            assert!(corners.large <= px(base * 1.5), "{radius}");
            assert!(corners.small <= corners.normal && corners.normal <= corners.large, "{radius}");
        }
        assert_eq!(Corners::from_setting(-3.0), square);
        assert_eq!(Corners::default(), default);
    }
}
