//! Colour maths for the scheme features: how far apart two colours look, how they look with
//! another kind of sight, and how to make one readable without losing its hue.

use gpui_kit::{Hsla, Rgba};

use crate::theme;

/// How somebody sees colour. Each kind is simulated at full strength.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vision {
    Full,
    Protan,
    Deutan,
    Tritan,
    Mono,
}

impl Vision {
    pub const ALL: [(Self, &'static str, &'static str); 5] = [
        (Self::Full, "Full colour", "The colours as they are"),
        (Self::Protan, "Protanopia", "Red and green look alike, and red looks dark"),
        (Self::Deutan, "Deuteranopia", "Red and green look alike"),
        (Self::Tritan, "Tritanopia", "Blue and green look alike, and yellow looks pink"),
        (Self::Mono, "No colour", "Only lightness is left"),
    ];
}

/// Machado, Oliveira and Fernandes 2009, severity 1.0, on linear light.
const PROTAN: [[f32; 3]; 3] =
    [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]];
const DEUTAN: [[f32; 3]; 3] =
    [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]];
const TRITAN: [[f32; 3]; 3] =
    [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]];
const LUMINANCE: [f32; 3] = [0.2126, 0.7152, 0.0722];

fn linear(color: Hsla) -> [f32; 3] {
    let color = color.to_rgb();
    [color.r, color.g, color.b].map(|part| {
        let part = part.clamp(0.0, 1.0);
        if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
    })
}

fn encoded(linear: [f32; 3]) -> Hsla {
    let [r, g, b] = linear.map(|part| {
        let part = part.clamp(0.0, 1.0);
        if part <= 0.0031308 { part * 12.92 } else { 1.055 * part.powf(1.0 / 2.4) - 0.055 }
    });
    Rgba { r, g, b, a: 1.0 }.into()
}

fn dot(row: [f32; 3], with: [f32; 3]) -> f32 {
    row[0] * with[0] + row[1] * with[1] + row[2] * with[2]
}

/// The colour as it looks to somebody with this kind of sight.
pub fn see(color: Hsla, vision: Vision) -> Hsla {
    let light = linear(color);
    let rows = match vision {
        Vision::Full => return color,
        Vision::Protan => PROTAN,
        Vision::Deutan => DEUTAN,
        Vision::Tritan => TRITAN,
        Vision::Mono => [LUMINANCE; 3],
    };
    encoded(rows.map(|row| dot(row, light)))
}

/// Lightness, green to red, blue to yellow. Equal steps look equally large.
pub fn oklab(color: Hsla) -> [f32; 3] {
    let light = linear(color);
    let cone = [
        [0.412_221_46, 0.536_332_55, 0.051_445_995],
        [0.211_903_5, 0.680_699_5, 0.107_396_96],
        [0.088_302_46, 0.281_718_85, 0.629_978_7],
    ]
    .map(|row| dot(row, light).cbrt());
    [
        [0.210_454_26, 0.793_617_8, -0.004_072_047],
        [1.977_998_5, -2.428_592_2, 0.450_593_7],
        [0.025_904_037, 0.782_771_77, -0.808_675_77],
    ]
    .map(|row| dot(row, cone))
}

fn from_oklab(lab: [f32; 3]) -> Option<Hsla> {
    let cone =
        [[1.0, 0.396_337_78, 0.215_803_76], [1.0, -0.105_561_346, -0.063_854_17], [1.0, -0.089_484_18, -1.291_485_5]]
            .map(|row| dot(row, lab).powi(3));
    let light = [
        [4.076_741_7, -3.307_711_6, 0.230_969_94],
        [-1.268_438, 2.609_757_4, -0.341_319_38],
        [-0.004_196_086, -0.703_418_6, 1.707_614_7],
    ]
    .map(|row| dot(row, cone));
    light.iter().all(|part| (-0.001..=1.001).contains(part)).then(|| encoded(light))
}

/// The same hue at another lightness, with no more colour than `most`.
pub fn relight(color: Hsla, light: f32, most: f32) -> Hsla {
    let [_, a, b] = oklab(color);
    let strength = a.hypot(b);
    let keep = if strength > most { most / strength } else { 1.0 };
    // Very light and very dark colours can hold less colour, so it fades until it fits.
    (0..=20)
        .map(|fade| keep * (1.0 - fade as f32 / 20.0))
        .find_map(|keep| from_oklab([light, a * keep, b * keep]))
        .unwrap_or(color)
}

/// How far apart two colours look. Below about 0.05 they are easy to mix up.
pub fn distance(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (oklab(a), oklab(b));
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt()
}

/// The colour itself when it reaches `min` contrast on every surface, otherwise the nearest
/// lightness of the same hue that does. Black or white when no lightness is enough.
pub fn readable(color: Hsla, surfaces: &[Hsla], min: f32) -> Hsla {
    // Saved colours are whole bytes, so the contrast is measured on what will be saved.
    let whole = |color: Hsla| theme::parse_hex(&theme::to_hex(color)).unwrap_or(color);
    let weakest = |color: Hsla| {
        surfaces.iter().map(|surface| theme::contrast(whole(color), whole(*surface))).fold(f32::INFINITY, f32::min)
    };
    if weakest(color) >= min {
        return color;
    }
    let light = oklab(color)[0];
    for step in 1..=200 {
        for up in [true, false] {
            let next = light + step as f32 * if up { 0.005 } else { -0.005 };
            if !(0.0..=1.0).contains(&next) {
                continue;
            }
            let moved = relight(color, next, f32::INFINITY);
            if weakest(moved) >= min {
                return moved;
            }
        }
    }
    let (white, black) = (gpui_kit::white(), gpui_kit::black());
    if weakest(white) >= weakest(black) { white } else { black }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Hsla {
        theme::parse_hex(text).unwrap()
    }

    #[test]
    fn oklab_matches_the_published_values() {
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.002);
        assert!(near(oklab(hex("#ffffff")), [1.0, 0.0, 0.0]));
        assert!(near(oklab(hex("#ff0000")), [0.628, 0.2249, 0.1258]));
        assert!(near(oklab(hex("#0000ff")), [0.452, -0.0325, -0.3115]));
        for color in ["#7cc38a", "#1f66d0", "#0a0e0b"] {
            assert_eq!(from_oklab(oklab(hex(color))).map(theme::to_hex).as_deref(), Some(color));
        }
    }

    #[test]
    fn simulated_sight_keeps_greys_and_merges_what_it_should() {
        for (vision, name, _) in Vision::ALL {
            for grey in ["#000000", "#777777", "#ffffff"] {
                assert!(distance(see(hex(grey), vision), hex(grey)) < 0.01, "{name} {grey}");
            }
        }
        let (red, green) = (hex("#b05a3c"), hex("#7a7a2c"));
        assert!(distance(see(red, Vision::Deutan), see(green, Vision::Deutan)) < 0.5 * distance(red, green));
        let mono = see(hex("#ff8800"), Vision::Mono).to_rgb();
        assert!((mono.r - mono.g).abs() < 0.001 && (mono.g - mono.b).abs() < 0.001);
    }

    #[test]
    fn readable_leaves_good_colours_alone_and_repairs_the_rest() {
        let dark = hex("#181818");
        let good = hex("#7cc38a");
        assert_eq!(readable(good, &[dark], 4.5), good);
        for (color, surface) in [("#333366", "#181818"), ("#eeeeaa", "#ffffff"), ("#808080", "#808080")] {
            let fixed = readable(hex(color), &[hex(surface)], 4.5);
            assert!(theme::contrast(hex(&theme::to_hex(fixed)), hex(surface)) >= 4.5, "{color}");
        }
        let blue = readable(hex("#2222aa"), &[dark], 4.5).to_rgb();
        assert!(blue.b > blue.r && blue.b > blue.g);
        let hopeless = readable(hex("#777777"), &[hex("#777777")], 21.0);
        assert!(["#ffffff", "#000000"].contains(&theme::to_hex(hopeless).as_str()));
    }
}
