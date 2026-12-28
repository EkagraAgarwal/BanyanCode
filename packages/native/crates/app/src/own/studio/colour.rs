//! Colour maths for the studio: OKLCH, contrast repairs, colour vision and whole schemes from two colours.

use gpui_kit::{Hsla, rgb};

use crate::theme;

/// A solid colour as `0xrrggbb`. The studio works on what is saved, so rounding never hides a failure.
pub type Hex = u32;

pub fn hsla(hex: Hex) -> Hsla {
    rgb(hex).into()
}

pub fn hex(color: Hsla) -> Hex {
    let color = color.to_rgb();
    pack([color.r, color.g, color.b])
}

fn pack(parts: [f32; 3]) -> Hex {
    parts.iter().fold(0, |all, part| (all << 8) | (part.clamp(0.0, 1.0) * 255.0).round() as u32)
}

pub fn ratio(a: Hex, b: Hex) -> f32 {
    theme::contrast(hsla(a), hsla(b))
}

/// Black reads better than white on anything lighter than this.
pub fn is_dark(color: Hex) -> bool {
    ratio(color, 0xffffff) > ratio(color, 0x000000)
}

fn linear(color: Hex) -> [f32; 3] {
    [16, 8, 0].map(|shift| {
        let part = ((color >> shift) & 0xff) as f32 / 255.0;
        if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
    })
}

fn encoded(parts: [f32; 3]) -> Hex {
    pack(parts.map(|part| {
        let part = part.clamp(0.0, 1.0);
        if part <= 0.003_130_8 { part * 12.92 } else { 1.055 * part.powf(1.0 / 2.4) - 0.055 }
    }))
}

fn times(matrix: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    matrix.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// Lightness 0 to 1, chroma from 0 (grey) to about 0.32, hue in degrees. Equal steps look equal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
}

fn oklab(color: Hex) -> [f32; 3] {
    let cones = times(
        [
            [0.412_221_46, 0.536_332_55, 0.051_445_995],
            [0.211_903_5, 0.680_699_5, 0.107_396_96],
            [0.088_302_46, 0.281_718_85, 0.629_978_7],
        ],
        linear(color),
    );
    times(
        [
            [0.210_454_26, 0.793_617_8, -0.004_072_047],
            [1.977_998_5, -2.428_592_2, 0.450_593_7],
            [0.025_904_037, 0.782_771_77, -0.808_675_77],
        ],
        cones.map(f32::cbrt),
    )
}

/// How different two colours look. Below about 0.05 small marks are hard to tell apart.
pub fn difference(a: Hex, b: Hex) -> f32 {
    let (a, b) = (oklab(a), oklab(b));
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt()
}

impl Lch {
    pub fn of(color: Hex) -> Self {
        let [l, a, b] = oklab(color);
        Self { l, c: a.hypot(b), h: b.atan2(a).to_degrees().rem_euclid(360.0) }
    }

    fn rgb(self) -> [f32; 3] {
        let (sin, cos) = self.h.to_radians().sin_cos();
        let cones = times(
            [
                [1.0, 0.396_337_78, 0.215_803_76],
                [1.0, -0.105_561_346, -0.063_854_17],
                [1.0, -0.089_484_18, -1.291_485_5],
            ],
            [self.l, self.c * cos, self.c * sin],
        )
        .map(|cone| cone.powi(3));
        times(
            [
                [4.076_741_7, -3.307_711_6, 0.230_969_94],
                [-1.268_438, 2.609_757_4, -0.341_319_4],
                [-0.004_196_086_3, -0.703_418_6, 1.707_614_7],
            ],
            cones,
        )
    }

    /// The nearest colour a screen can show with this lightness and hue. Only the chroma gives way.
    pub fn hex(self) -> Hex {
        let shown = |c: f32| Self { c, ..self }.rgb();
        let fits = |c: f32| shown(c).iter().all(|part| (-0.000_5..=1.000_5).contains(part));
        if fits(self.c) {
            return encoded(shown(self.c));
        }
        let (mut low, mut high) = (0.0, self.c);
        for _ in 0..14 {
            let middle = (low + high) / 2.0;
            if fits(middle) { low = middle } else { high = middle }
        }
        encoded(shown(low))
    }
}

/// Moves the lightness of a colour, and nothing else, just far enough to reach a contrast.
/// Nothing when even the end of the scale is not enough.
pub fn nudge(color: Hex, against: Hex, goal: f32, lighter: bool) -> Option<Hex> {
    if ratio(color, against) >= goal {
        return Some(color);
    }
    let own = Lch::of(color);
    let end = if lighter { 1.0 } else { 0.0 };
    let at = |share: f32| Lch { l: own.l + (end - own.l) * share, ..own }.hex();
    if ratio(at(1.0), against) < goal {
        return None;
    }
    // A colour on the wrong side first gets worse, so look for the last share that is still too little.
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..12 {
        let middle = (low + high) / 2.0;
        if ratio(at(middle), against) >= goal && is_beyond(at(middle), against, lighter) {
            high = middle;
        } else {
            low = middle;
        }
    }
    Some(at(high))
}

fn is_beyond(color: Hex, against: Hex, lighter: bool) -> bool {
    let light = |color: Hex| ratio(color, 0x000000);
    if lighter { light(color) >= light(against) } else { light(color) <= light(against) }
}

/// Ways of seeing colour, for checking a scheme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vision {
    #[default]
    Normal,
    Protanopia,
    Deuteranopia,
    Tritanopia,
    Grey,
}

impl Vision {
    pub const ALL: [(Self, &'static str, &'static str); 5] = [
        (Self::Normal, "Normal", "All colours"),
        (Self::Protanopia, "No red", "Protanopia: red looks dark, and red and green look alike"),
        (Self::Deuteranopia, "No green", "Deuteranopia, the most common: red and green look alike"),
        (Self::Tritanopia, "No blue", "Tritanopia: blue and green look alike"),
        (Self::Grey, "No colour", "Only light and dark"),
    ];

    /// Machado, Oliveira and Fernandes (2009) at full severity, in linear light.
    pub fn see(self, color: Hex) -> Hex {
        let matrix = match self {
            Self::Normal => return color,
            Self::Protanopia => {
                [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]]
            }
            Self::Deuteranopia => {
                [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]]
            }
            Self::Tritanopia => {
                [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]]
            }
            Self::Grey => [[0.2126, 0.7152, 0.0722]; 3],
        };
        encoded(times(matrix, linear(color)))
    }
}

fn apart(a: f32, b: f32) -> f32 {
    let turn = (a - b).rem_euclid(360.0);
    turn.min(360.0 - turn)
}

/// Turns a hue a little towards another, so a set feels related without losing its meaning.
fn lean(hue: f32, towards: f32) -> f32 {
    let turn = (towards - hue + 180.0).rem_euclid(360.0) - 180.0;
    (hue + (turn * 0.15).clamp(-8.0, 8.0)).rem_euclid(360.0)
}

const EDITS: f32 = 148.0;
const READING: f32 = 236.0;
const WEB: f32 = 302.0;
const ATTENTION: f32 = 78.0;
const ERROR: f32 = 26.0;
/// Hues with room around them for "active now", when the main action's own hue already means something.
const GAPS: [f32; 3] = [194.0, 112.0, 344.0];

/// Below this a colour reads as grey and its hue means nothing.
const COLOURED: f32 = 0.035;

/// All ten colours of a scheme from the window and the main action.
pub fn fill(window: Hex, action: Hex) -> [Hex; 10] {
    let (bg, main) = (Lch::of(window), Lch::of(action));
    let dark = is_dark(window);
    let coloured = main.c >= COLOURED;
    let (light, chroma) = (if dark { 0.80 } else { 0.48 }, if coloured { main.c.clamp(0.08, 0.15) } else { 0.10 });
    let text = Lch { l: if dark { 0.93 } else { 0.24 }, c: (bg.c * 0.8).min(0.02), h: bg.h };
    let mark = |hue: f32, lift: f32| {
        let h = if coloured { lean(hue, main.h) } else { hue };
        Lch { l: light + if dark { lift } else { lift * 0.6 }, c: chroma, h }.hex()
    };
    let known = [EDITS, READING, WEB, ATTENTION, ERROR];
    let free = |hue: f32| known.iter().all(|other| apart(hue, *other) >= 28.0);
    let active = if coloured && free(main.h) {
        main.h
    } else {
        let wanted = if coloured { main.h } else { GAPS[0] };
        GAPS.into_iter().min_by(|a, b| apart(*a, wanted).total_cmp(&apart(*b, wanted))).unwrap_or(GAPS[0])
    };
    [
        window,
        text.hex(),
        action,
        mark(EDITS, 0.0),
        Lch { l: light + 0.05, c: chroma, h: active }.hex(),
        mark(READING, 0.0),
        mark(WEB, -0.02),
        mark(ATTENTION, 0.03),
        mark(ERROR, -0.06),
        Lch { l: if dark { 0.72 } else { 0.64 }, c: 0.05, h: lean(68.0, bg.h) }.hex(),
    ]
}

/// The window and main action for the other mode: the same hues, the opposite lightness.
pub fn counterpart(window: Hex, action: Hex) -> (Hex, Hex) {
    let (bg, main) = (Lch::of(window), Lch::of(action));
    let to_dark = !is_dark(window);
    let window = if to_dark {
        Lch { l: 0.19, c: bg.c.min(0.014), h: bg.h }
    } else {
        Lch { l: 0.978, c: (bg.c * 0.5).min(0.010), h: bg.h }
    };
    let light = match (main.c >= COLOURED, to_dark) {
        (true, true) => 0.80,
        (true, false) => 0.48,
        (false, true) => 0.94,
        (false, false) => 0.22,
    };
    (window.hex(), Lch { l: light, ..main }.hex())
}

/// Numbers that look random but follow from the seed, so a proposal can be tested.
pub struct Dice(pub u64);

impl Dice {
    /// From 0 to 1. This is splitmix64.
    pub fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.roll()
    }

    /// A calm dark window and a main action whose hue goes with it.
    pub fn pair(&mut self) -> (Hex, Hex) {
        let hue = self.between(0.0, 360.0);
        let turn = [0.0, 30.0, -30.0, 150.0, 180.0, 210.0][(self.roll() * 6.0) as usize % 6];
        let window = Lch { l: self.between(0.15, 0.235), c: self.between(0.0, 0.022), h: hue };
        let action = Lch {
            l: self.between(0.74, 0.84),
            c: self.between(0.08, 0.15),
            h: (hue + turn + self.between(-10.0, 10.0)).rem_euclid(360.0),
        };
        (window.hex(), action.hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklch_matches_known_values_and_round_trips() {
        let red = Lch::of(0xff0000);
        assert!((red.l - 0.628).abs() < 0.002 && (red.c - 0.2577).abs() < 0.002 && (red.h - 29.23).abs() < 0.2);
        let white = Lch::of(0xffffff);
        assert!((white.l - 1.0).abs() < 0.001 && white.c < 0.001);
        for color in [0x000000, 0xffffff, 0x123456, 0xff0000, 0x00ff00, 0x0000ff, 0xe0b15c, 0x7f7f7f] {
            assert_eq!(Lch::of(color).hex(), color, "{color:06x}");
        }
    }

    #[test]
    fn a_colour_no_screen_can_show_keeps_its_lightness_and_hue() {
        for h in (0..360).step_by(15) {
            let wanted = Lch { l: 0.6, c: 0.4, h: h as f32 };
            let got = Lch::of(wanted.hex());
            assert!((got.l - 0.6).abs() < 0.01, "{got:?}");
            assert!(apart(got.h, wanted.h) < 2.0, "{got:?}");
        }
    }

    #[test]
    fn a_nudge_reaches_the_goal_and_hardly_more() {
        for (color, against, lighter) in
            [(0x666666, 0x181818, true), (0x2f7a44, 0x0a0e0b, true), (0x9aa0ff, 0xffffff, false)]
        {
            let got = nudge(color, against, 4.5, lighter).unwrap();
            assert!((4.5..4.62).contains(&ratio(got, against)), "{got:06x} {}", ratio(got, against));
            assert!(apart(Lch::of(got).h, Lch::of(color).h) < 4.0 || Lch::of(color).c < COLOURED);
        }
        assert_eq!(nudge(0xffffff, 0x000000, 4.5, true), Some(0xffffff));
        assert_eq!(nudge(0x777777, 0x808080, 4.5, true), None);
        // Starts on the wrong side of the surface and has to cross it.
        assert!(ratio(nudge(0x101010, 0x303030, 4.5, true).unwrap(), 0x303030) >= 4.5);
    }

    #[test]
    fn colour_vision_leaves_greys_alone_and_merges_red_and_green() {
        for (vision, ..) in Vision::ALL {
            for grey in [0x000000, 0x7f7f7f, 0xffffff] {
                assert!(difference(vision.see(grey), grey) < 0.01, "{vision:?} {grey:06x}");
            }
        }
        let (red, green) = (0xc05040, 0x708030);
        assert!(
            difference(Vision::Deuteranopia.see(red), Vision::Deuteranopia.see(green)) < difference(red, green) / 2.0
        );
        let grey = Vision::Grey.see(0x3366cc);
        assert_eq!((grey >> 16, grey >> 8 & 0xff), (grey & 0xff, grey & 0xff));
    }

    #[test]
    fn a_filled_scheme_has_marks_that_can_be_told_apart() {
        let windows = [0x181818, 0x0a1016, 0x2a1f33, 0xffffff, 0xf3f7f9, 0xf5ead8];
        for window in windows {
            for hue in (0..360).step_by(10) {
                for c in [0.0, 0.06, 0.14, 0.25] {
                    let l = if is_dark(window) { 0.8 } else { 0.5 };
                    let action = Lch { l, c, h: hue as f32 }.hex();
                    let seeds = fill(window, action);
                    assert_eq!((seeds[0], seeds[2]), (window, action));
                    let marks = [seeds[3], seeds[4], seeds[5], seeds[6], seeds[7], seeds[8]];
                    for (ix, a) in marks.iter().enumerate() {
                        for b in &marks[ix + 1..] {
                            assert!(difference(*a, *b) > 0.04, "{window:06x} {action:06x}: {a:06x} {b:06x}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_other_mode_keeps_the_hue_and_swaps_the_light() {
        let (window, action) = counterpart(0x0a1016, 0x5fc7c0);
        assert!(!is_dark(window) && ratio(window, action) > 3.0);
        assert!(apart(Lch::of(action).h, Lch::of(0x5fc7c0).h) < 3.0);
        let (back, _) = counterpart(window, action);
        assert!(is_dark(back));
    }
}
