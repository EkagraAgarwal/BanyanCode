//! The colours a tree look adds, mixed from the palette in use.

use banyan_scene::tree::Hue;
use gpui_kit::Hsla;

use crate::paint::mix;
use crate::theme::Palette;

/// How far foliage stays from every tool call's colour, as a distance in OKLab.
const APART: f32 = 0.07;
/// How far foliage stays from the window's colour, so the crown does not vanish.
const SEEN: f32 = 0.09;

pub struct Tints([Hsla; Hue::ALL.len()]);

impl Tints {
    pub fn of(p: &Palette) -> Self {
        let calls = calls(p).map(lab);
        Self(Hue::ALL.map(|hue| {
            let color = wanted(p, hue);
            if hue.is_foliage() { quiet(color, p, &calls) } else { color }
        }))
    }

    pub fn get(&self, hue: Hue) -> Hsla {
        self.0[hue as usize]
    }
}

/// What a cube of the crown can mean. Agent calls are left out: they share the leaves' own green in every scheme.
fn calls(p: &Palette) -> [Hsla; 8] {
    [p.sky, p.sky_light, p.leaf, p.bark, p.lime, p.violet, p.amber, p.coral]
}

fn wanted(p: &Palette, hue: Hue) -> Hsla {
    let (light, deep) = if p.dark { (p.text, p.bg) } else { (p.bg, p.text) };
    let either = |dark: f32, light: f32| if p.dark { dark } else { light };
    let pink = mix(p.coral, p.violet, 0.45);
    let snow = mix(light, deep, either(0.18, 0.07));
    match hue {
        Hue::Fresh => mix(mix(p.foliage, p.amber, 0.2), light, 0.16),
        Hue::Needles => mix(mix(p.foliage, p.sky, 0.22), deep, 0.22),
        Hue::Blossom => mix(pink, light, 0.38),
        Hue::BlossomLight => mix(pink, light, 0.58),
        Hue::Gold => mix(p.amber, p.soil, 0.45),
        Hue::Orange => mix(mix(p.amber, p.coral, 0.55), p.soil, 0.5),
        Hue::Rust => mix(p.coral, p.soil, 0.62),
        Hue::Frost => mix(p.foliage, snow, 0.4),
        Hue::Snow => snow,
        Hue::PaleBark => mix(light, p.wood, either(0.38, 0.34)),
        Hue::BarkMark => mix(p.soil, deep, 0.35),
        Hue::Sand => mix(mix(p.amber, p.wood, 0.6), p.bg, either(0.38, 0.55)),
        Hue::Stone => mix(p.faint, p.bg, either(0.42, 0.5)),
        Hue::StoneDark => mix(p.faint, p.bg, either(0.62, 0.3)),
        Hue::Water => mix(p.sky, p.bg, either(0.5, 0.45)),
        Hue::WaterDeep => mix(p.sky, p.bg, either(0.68, 0.28)),
        Hue::Tray => mix(mix(p.coral, p.soil, 0.6), deep, 0.25),
        Hue::Tuft => mix(p.grass, p.leaf, 0.35),
        Hue::Flower => mix(p.violet, light, 0.45),
        Hue::Cap => mix(p.coral, p.soil, 0.35),
    }
}

/// The nearest calmer tone that no tool call could be mistaken for, whatever colours the user picked.
fn quiet(color: Hsla, p: &Palette, calls: &[[f32; 3]]) -> Hsla {
    let bg = lab(p.bg);
    let room = |color: Hsla| {
        let own = lab(color);
        let near = calls.iter().map(|call| distance(own, *call)).fold(f32::MAX, f32::min);
        (near / APART).min(distance(own, bg) / SEEN)
    };
    let mut best = (room(color), color);
    for step in 1..=12 {
        if best.0 >= 1.0 {
            break;
        }
        for toward in [p.bg, p.soil, p.text] {
            let tried = mix(color, toward, step as f32 * 0.05);
            let room = room(tried);
            if room > best.0 {
                best = (room, tried);
            }
        }
    }
    best.1
}

fn lab(color: Hsla) -> [f32; 3] {
    let color = color.to_rgb();
    let [r, g, b] = [color.r, color.g, color.b]
        .map(|part| if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) });
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::SCHEMES;

    #[test]
    fn foliage_of_every_season_stays_apart_from_tool_calls_in_every_scheme() {
        for scheme in SCHEMES {
            for dark in [true, false] {
                let p = scheme.palette(dark);
                let tints = Tints::of(&p);
                let calls = calls(&p).map(lab);
                let leaves = Hue::ALL.into_iter().filter(|hue| hue.is_foliage());
                for (name, color) in leaves
                    .map(|hue| (format!("{hue:?}"), tints.get(hue)))
                    .chain([("Summer".to_owned(), p.foliage)])
                {
                    let near = calls.iter().map(|call| distance(lab(color), *call)).fold(f32::MAX, f32::min);
                    assert!(near >= APART, "{} dark {dark}: {name} is {near:.3} from a tool call", scheme.id);
                    let seen = distance(lab(color), lab(p.bg));
                    assert!(seen >= SEEN, "{} dark {dark}: {name} is {seen:.3} from the window", scheme.id);
                }
            }
        }
    }

    #[test]
    fn tints_are_solid_and_finite_even_when_every_colour_is_the_same() {
        let mut p = SCHEMES[0].palette(true);
        for color in [&mut p.sky, &mut p.leaf, &mut p.coral, &mut p.amber, &mut p.violet, &mut p.soil, &mut p.wood] {
            *color = p.bg;
        }
        let tints = Tints::of(&p);
        for hue in Hue::ALL {
            let color = tints.get(hue).to_rgb();
            assert!([color.r, color.g, color.b].iter().all(|part| part.is_finite()) && color.a == 1.0);
        }
    }
}
