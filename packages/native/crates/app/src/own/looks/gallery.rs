//! The looks that come with the app, and the one that is made up on the spot.

use std::collections::BTreeMap;

use gpui_kit::{Hsla, hsla, rgb};

use super::setup::{self, Group, HEADER, Origin};
use crate::settings::{Appearance, Backdrop, Density, Settings};
use crate::theme::{self, Palette, ROLES, Scheme};

/// Ten colours in the order of [`Scheme`].
type Seeds = [u32; 10];

pub struct Look {
    pub name: &'static str,
    pub line: &'static str,
    /// How it differs from [`PLAIN`].
    text: &'static str,
    /// Colours of its own, dark and light, over the scheme.
    colours: Option<(Seeds, Seeds)>,
}

/// What every look starts from, so that trying one never leaves parts of another. Fonts and the
/// reading options are the user's and stay.
const PLAIN: &str = "mode: system
scheme: neutral
dark colours: none
light colours: none
text size: 14
code text size: 12.5
corner roundness: 8
density: comfortable
backdrop: off
translucency: 25%
see-through stage: on
see-through chat: on
see-through sidebar: on
motion: on
3d camera: on
small trees: on
sessions list: on
chat: on
timeline: on
chat width: 440";

pub const LOOKS: &[Look] = &[
    Look {
        name: "Quiet",
        line: "Soft greys, nothing extra, nothing moves.",
        text: "motion: off\nsmall trees: off\ntimeline: off\ncorner roundness: 10",
        colours: Some((
            [0x1c1c1d, 0xd6d6d4, 0xd6d6d4, 0x93b59a, 0xa9b8cc, 0x9bb1bd, 0xb0a6c6, 0xcfb27e, 0xdb948b, 0xa89b8c],
            [0xf6f6f4, 0x2c2c2b, 0x2c2c2b, 0x3f6f4c, 0x3f5f8c, 0x3f6475, 0x62548c, 0x7d5a1e, 0x9c443b, 0x94836e],
        )),
    },
    Look {
        name: "Studio",
        line: "Dark, roomy and round, with everything switched on.",
        text: "mode: dark\ncorner roundness: 12\nchat width: 480",
        colours: None,
    },
    Look {
        name: "Terminal room",
        line: "Black, square and tight, with green for the work.",
        text: "mode: dark\ntext size: 13\ncode text size: 12\ncorner roundness: 0\ndensity: compact\n3d camera: off",
        colours: Some((
            [0x050705, 0xc4d8c2, 0x6fdc7c, 0x6fdc7c, 0xb6f25e, 0x74c7cf, 0xa9a6e6, 0xe6c15a, 0xf08372, 0xa8946f],
            [0xf4f7f2, 0x16241a, 0x1d6b33, 0x1d6b33, 0x476b0e, 0x1c626b, 0x55489c, 0x7a5a08, 0xa23a2a, 0x8c7850],
        )),
    },
    Look {
        name: "Paper desk",
        line: "Warm paper and ink, for long reading by day.",
        text: "mode: light\ntext size: 15\ncode text size: 13\ncorner roundness: 4\nsmall trees: off\nchat width: 520",
        colours: Some((
            [0x1d1a16, 0xe9dfd0, 0xd9b38c, 0x9cc08a, 0xe0b26a, 0x93b7c9, 0xc2a6d0, 0xe5bd62, 0xe58d7c, 0xb79a78],
            [0xf5efe3, 0x2a241c, 0x6b3d1e, 0x3f6630, 0x7a4a10, 0x2f5a70, 0x67447f, 0x7f5406, 0x9a3626, 0x967754],
        )),
    },
    Look {
        name: "Big text",
        line: "Large letters and strong contrast, easy from a distance.",
        text: "scheme: contrast\ntext size: 18\ncode text size: 16\nchat width: 600\nsessions list: off\nsmall trees: off",
        colours: None,
    },
    Look {
        name: "Low power",
        line: "A still picture and a solid window, to save the battery.",
        text: "mode: dark\nmotion: off\n3d camera: off\nsmall trees: off\ntimeline: off\ncorner roundness: 6\ndensity: compact",
        colours: None,
    },
    Look {
        name: "Presentation",
        line: "Light, large and tidy, for a shared screen.",
        text: "mode: light\ntext size: 17\ncode text size: 15\nsessions list: off\nsmall trees: off\ncorner roundness: 10\nchat width: 560",
        colours: None,
    },
    Look {
        name: "Night shift",
        line: "Dim and warm, with little blue, for late hours.",
        text: "mode: dark\nsmall trees: off\ncorner roundness: 10",
        colours: Some((
            [0x14100c, 0xd9c4a5, 0xd99a5b, 0xa9b06a, 0xe8a95c, 0xb0ab98, 0xc79a92, 0xe6b85a, 0xe27b62, 0xa88358],
            [0xf3e9d8, 0x32261a, 0x84450f, 0x55601a, 0x8a4c08, 0x5b5a48, 0x7c4640, 0x7d5406, 0x9c3520, 0x94703f],
        )),
    },
    Look {
        name: "Glass house",
        line: "Cool blues, and the desktop shows through the window.",
        text: "scheme: tide\nbackdrop: blur\ntranslucency: 30%\nsee-through chat: off\ncorner roundness: 14",
        colours: None,
    },
    Look {
        name: "Control desk",
        line: "Small and dense, with every panel open.",
        text: "mode: dark\nscheme: dusk\ntext size: 12.5\ncode text size: 11.5\ncorner roundness: 4\ndensity: compact\nchat width: 400",
        colours: None,
    },
    Look {
        name: "Orchard",
        line: "Leaf green and bark, with the other trees around.",
        text: "scheme: banyan\ncorner roundness: 14",
        colours: None,
    },
    Look {
        name: "Drawing board",
        line: "Pale lines on deep blue, like a plan on the wall.",
        text: "mode: dark\ntext size: 13.5\ncorner roundness: 2\nchat width: 420",
        colours: Some((
            [0x10233f, 0xdfe9f7, 0xf2f6fc, 0x8fd6b0, 0x9fd0ff, 0x8fc4ea, 0xc3b5f5, 0xf2cc78, 0xffa294, 0xc9b79a],
            [0xeef3fa, 0x12294a, 0x12294a, 0x1f6b46, 0x1a56a8, 0x215f86, 0x5a43a6, 0x7c5508, 0xa53426, 0x84704f],
        )),
    },
];

impl Look {
    /// The settings with this look on. Everything that is not part of a look stays.
    pub fn over(&self, settings: &Settings) -> Settings {
        let text = format!("{HEADER}\n{PLAIN}\n{}", self.text);
        let mut next =
            setup::apply(settings, &text, Origin::Here).map_or_else(|_| settings.clone(), |look| look.settings);
        if let Some((dark, light)) = self.colours {
            next.dark_colors = painted(dark.map(|hex| rgb(hex).into()), true);
            next.light_colors = painted(light.map(|hex| rgb(hex).into()), false);
        }
        next
    }
}

/// All roles worked out from ten colours, the way a built-in scheme does it.
fn painted(seeds: [Hsla; 10], dark: bool) -> BTreeMap<String, String> {
    let palette = Scheme { id: "", name: "", dark: seeds.map(hex), light: seeds.map(hex) }.palette(dark);
    ROLES.iter().filter_map(|(role, _)| Some(((*role).to_owned(), theme::to_hex(palette.get(role)?)))).collect()
}

fn hex(color: Hsla) -> u32 {
    let color = color.to_rgb();
    let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u32;
    byte(color.r) << 16 | byte(color.g) << 8 | byte(color.b)
}

/// The same seed always gives the same look, so a surprise can be found again.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (self.next() >> 40) as f32 / (1u64 << 24) as f32 * (high - low)
    }

    fn chance(&mut self, share: f32) -> bool {
        self.between(0.0, 1.0) < share
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[(self.next() % from.len() as u64) as usize]
    }
}

const FIRST: &[&str] = &[
    "Amber", "Birch", "Cedar", "Copper", "Dawn", "Early", "Fern", "Harbour", "Hollow", "Indigo", "Juniper", "Late",
    "Linen", "Low", "Mallow", "North", "Olive", "Pebble", "Plum", "Rain", "River", "Rust", "Salt", "Slate", "Still",
    "Thistle", "Upper", "Winter",
];
const SECOND: &[&str] = &[
    "attic", "bay", "bridge", "canal", "corner", "court", "field", "gate", "hall", "hill", "island", "kiosk", "lane",
    "library", "market", "mill", "orchard", "pier", "porch", "quay", "room", "station", "terrace", "yard",
];

pub fn name(seed: u64) -> String {
    let mut dice = Dice(seed ^ 0x6e61_6d65);
    format!("{} {}", dice.pick(FIRST), dice.pick(SECOND))
}

/// A made-up look. Text always stays readable and sizes sane. Parts in `keep` stay as they are.
pub fn surprise(seed: u64, settings: &Settings, keep: &[Group]) -> Settings {
    let mut dice = Dice(seed);
    let mut next = settings.clone();
    next.appearance = if dice.chance(0.62) { Appearance::Dark } else { Appearance::Light };
    next.scheme = theme::SCHEMES[0].id.into();
    // The other mode gets matching colours, for when the user switches.
    let mood = Mood::roll(&mut dice);
    next.dark_colors = painted(mood.seeds(true), true);
    next.light_colors = painted(mood.seeds(false), false);

    next.font_size = dice.pick(&[13.0, 13.5, 14.0, 14.0, 14.5, 15.0, 16.0]);
    next.code_font_size = next.font_size - dice.pick(&[1.0, 1.5]);
    next.radius = dice.pick(&[0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0]);
    next.density = if dice.chance(0.35) { Density::Compact } else { Density::Comfortable };
    // Nobody knows what is behind a see-through window, so its text could not be promised to be readable.
    next.window.backdrop = Backdrop::Off;
    next.effects.motion = settings.effects.motion && dice.chance(0.85);
    next.effects.three_d = dice.chance(0.75);
    next.effects.scenery = dice.chance(0.6);
    next.show_sessions = dice.chance(0.8);
    next.show_chat = true;
    next.show_timeline = dice.chance(0.7);
    next.chat_width = dice.pick(&[400.0, 420.0, 440.0, 480.0, 520.0]);
    setup::copy(settings, &mut next, keep);
    next
}

/// The character of a made-up scheme, shared by its dark and light side.
struct Mood {
    ground: f32,
    /// How coloured the window is. Most looks stay near grey.
    tint: f32,
    main: f32,
    vivid: f32,
    depth: f32,
    shift: [f32; 7],
}

impl Mood {
    fn roll(dice: &mut Dice) -> Self {
        let ground = dice.between(0.0, 1.0);
        Self {
            ground,
            tint: if dice.chance(0.4) { dice.between(0.0, 0.05) } else { dice.between(0.06, 0.34) },
            main: (ground + dice.pick(&[0.0, 0.08, 0.42, 0.5, 0.58, 0.92])).fract(),
            vivid: dice.between(0.38, 0.8),
            depth: dice.between(0.0, 1.0),
            shift: std::array::from_fn(|_| dice.between(-1.0, 1.0)),
        }
    }

    fn seeds(&self, dark: bool) -> [Hsla; 10] {
        let bg = if dark {
            hsla(self.ground, self.tint, 0.03 + 0.08 * self.depth, 1.0)
        } else {
            hsla(self.ground, self.tint, 0.94 + 0.05 * self.depth, 1.0)
        };
        let ink = hsla(self.ground, self.tint * 0.6, if dark { 0.88 } else { 0.12 }, 1.0);
        let text = readable(ink, &surfaces(bg, ink), 9.0);
        // Text is mixed into raised surfaces, so the check is against the ones this text really gives.
        let surfaces = surfaces(bg, text);
        let [leaf, lime, sky, violet, amber, coral, bark] = self.shift;
        // Edits stay green, errors red and warnings amber in every look: the colours mean something.
        let hue = |home: f32, by: f32, reach: f32| (home + by * reach).rem_euclid(1.0);
        let mark =
            |hue: f32, vivid: f32| readable(hsla(hue, vivid, if dark { 0.7 } else { 0.36 }, 1.0), &surfaces, 4.6);
        [
            bg,
            text,
            mark(self.main, self.vivid),
            mark(hue(0.37, leaf, 0.045), self.vivid * 0.75),
            mark(hue(self.main, lime, 0.03), (self.vivid * 1.15).min(0.95)),
            mark(hue(0.555, sky, 0.03), self.vivid * 0.8),
            mark(hue(0.74, violet, 0.035), self.vivid * 0.8),
            mark(hue(0.108, amber, 0.02), (self.vivid * 1.1).min(0.95)),
            mark(hue(0.01, coral, 0.016), (self.vivid * 1.1).min(0.95)),
            mark(hue(0.085, bark, 0.02), 0.32),
        ]
    }
}

/// Everything small text is drawn on.
fn surfaces(bg: Hsla, text: Hsla) -> [Hsla; 3] {
    let shown = Scheme { id: "", name: "", dark: [hex(bg), hex(text), 0, 0, 0, 0, 0, 0, 0, 0], light: [0; 10] };
    let Palette { bg, raised, lifted, .. } = shown.palette(true);
    [bg, raised, lifted]
}

/// Moves a colour away from its surroundings until it reads well there.
fn readable(mut color: Hsla, on: &[Hsla], least: f32) -> Hsla {
    let dark = on.iter().all(|surface| theme::contrast(*surface, rgb(0xffffff).into()) > 4.6);
    let solid = |color: Hsla| rgb(hex(color)).into();
    for _ in 0..60 {
        if on.iter().all(|surface| theme::contrast(solid(color), *surface) >= least) {
            break;
        }
        color.l = (color.l + if dark { 0.015 } else { -0.015 }).clamp(0.0, 1.0);
    }
    color
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worst(palette: &Palette, color: Hsla) -> f32 {
        [palette.bg, palette.raised, palette.lifted].iter().map(|on| theme::contrast(color, *on)).fold(21.0, f32::min)
    }

    fn check(settings: &Settings, who: &str) {
        for dark in [true, false] {
            let p = theme::effective(settings, &settings.scheme, dark);
            assert!(worst(&p, p.text) >= 7.0, "{who} dark={dark} text {}", worst(&p, p.text));
            assert!(worst(&p, p.muted) >= 4.5, "{who} dark={dark} muted {}", worst(&p, p.muted));
            assert!(worst(&p, p.faint) >= 3.0, "{who} dark={dark} faint {}", worst(&p, p.faint));
            for (role, least) in [
                ("accent", 4.0),
                ("leaf", 4.0),
                ("lime", 4.0),
                ("sky", 4.0),
                ("violet", 4.0),
                ("amber", 4.0),
                ("coral", 4.0),
                ("bark", 3.0),
            ] {
                let ratio = worst(&p, p.get(role).unwrap());
                assert!(ratio >= least, "{who} dark={dark} {role} {ratio}");
            }
            assert!(theme::contrast(p.bg, p.accent) >= 4.5, "{who} dark={dark} main button");
        }
    }

    #[test]
    fn designed_looks_are_complete_and_readable() {
        let mut names: Vec<_> = LOOKS.iter().map(|look| look.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), LOOKS.len());
        for look in LOOKS {
            let text = format!("{HEADER}\n{PLAIN}\n{}", look.text);
            let read = setup::apply(&Settings::default(), &text, Origin::Elsewhere).unwrap();
            assert!(read.skipped.is_empty(), "{}: {:?}", look.name, read.skipped);
            check(&look.over(&Settings::default()), look.name);
        }
    }

    #[test]
    fn a_look_does_not_depend_on_the_one_before() {
        let fresh = Settings::default();
        for before in LOOKS {
            for look in LOOKS {
                assert_eq!(look.over(&before.over(&fresh)), look.over(&fresh));
            }
        }
    }

    #[test]
    fn looks_leave_fonts_and_private_things_alone() {
        let mut settings = Settings { font: "Inter".into(), recent: vec!["/a".into()], ..Settings::default() };
        settings.extras.insert("people".into(), serde_json::json!({ "on": true }));
        for look in LOOKS {
            let next = look.over(&settings);
            assert_eq!((next.font.as_str(), &next.recent, &next.extras), ("Inter", &settings.recent, &settings.extras));
        }
    }

    #[test]
    fn surprises_are_always_readable_and_sane() {
        let settings = Settings::default();
        for seed in 0..4000u64 {
            let look = surprise(seed.wrapping_mul(0x5851_f42d_4c95_7f2d), &settings, &[]);
            check(&look, &format!("seed {seed}"));
            assert!((12.0..=16.0).contains(&look.font_size) && (11.0..=15.0).contains(&look.code_font_size));
            assert!((0.0..=14.0).contains(&look.radius) && (320.0..=560.0).contains(&look.chat_width));
            assert!(look.show_chat && look.window.backdrop == Backdrop::Off);
        }
    }

    #[test]
    fn a_seed_can_be_found_again_and_seeds_differ() {
        let settings = Settings::default();
        assert_eq!(surprise(7, &settings, &[]), surprise(7, &settings, &[]));
        let schemes: std::collections::HashSet<_> =
            (0..200).map(|seed| surprise(seed, &settings, &[]).dark_colors["accent"].clone()).collect();
        assert!(schemes.len() > 150);
        assert_eq!(name(7), name(7));
    }

    #[test]
    fn kept_parts_do_not_move() {
        let settings = LOOKS[3].over(&Settings { font_size: 12.0, ..Settings::default() });
        let everything = Group::ALL.map(|(group, _)| group);
        for seed in 0..200 {
            assert_eq!(surprise(seed, &settings, &everything), settings);
            let look = surprise(seed, &settings, &[Group::Colours]);
            assert_eq!(look.dark_colors, settings.dark_colors);
            assert_eq!((look.appearance, &look.scheme), (settings.appearance, &settings.scheme));
        }
    }

    #[test]
    fn nothing_starts_to_move_for_someone_who_turned_motion_off() {
        let mut settings = Settings::default();
        settings.effects.motion = false;
        assert!((0..300).all(|seed| !surprise(seed, &settings, &[]).effects.motion));
    }
}
