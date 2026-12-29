//! How ANSI colours become palette colours.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor, Rgb};
use gpui_kit::{Hsla, Rgba, rgb};

use crate::theme::Palette;

/// The sixteen named colours plus the defaults, worked out from the palette.
#[derive(Clone, Copy, Debug)]
pub struct TermColors {
    pub fg: Hsla,
    pub bg: Hsla,
    pub cursor: Hsla,
    pub selection: Hsla,
    named: [Hsla; 16],
    dim: [Hsla; 8],
}

fn mix(a: Hsla, b: Hsla, share: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let blend = |x: f32, y: f32| x + (y - x) * share;
    Rgba { r: blend(a.r, b.r), g: blend(a.g, b.g), b: blend(a.b, b.b), a: blend(a.a, b.a) }.into()
}

/// One step lighter along the colour's own lightness. In light mode the step
/// is small and capped, so a bright colour still reads on a pale background.
fn lighten(color: Hsla, dark: bool) -> Hsla {
    let l = if dark { color.l + (1.0 - color.l) * 0.30 } else { (color.l + 0.10).min(0.52) };
    Hsla { l: l.clamp(0.0, 1.0), ..color }
}

fn from_rgb(value: Rgb) -> Hsla {
    let hex = (value.r as u32) * 65536 + (value.g as u32) * 256 + value.b as u32;
    rgb(hex).into()
}

impl TermColors {
    /// `bg` is the window colour, already made sheer by the caller.
    pub fn new(p: &Palette, bg: Hsla) -> Self {
        let dark = p.dark;
        let grey = |share: f32| mix(p.bg, p.text, share);
        let named = [
            grey(if dark { 0.30 } else { 0.72 }),
            p.coral,
            p.leaf,
            p.amber,
            p.sky,
            p.violet,
            p.sky_light,
            grey(if dark { 0.82 } else { 0.55 }),
            grey(if dark { 0.52 } else { 0.38 }),
            lighten(p.coral, dark),
            lighten(p.leaf, dark),
            lighten(p.amber, dark),
            lighten(p.sky, dark),
            lighten(p.violet, dark),
            lighten(p.sky_light, dark),
            if dark { p.text } else { grey(0.82) },
        ];
        let dim = std::array::from_fn(|i| mix(named[i], bg, 0.45));
        Self { fg: p.text, bg, cursor: p.text, selection: p.lime.opacity(0.35), named, dim }
    }

    pub fn named(&self, index: usize) -> Hsla {
        self.named[index.min(15)]
    }

    /// The colour for a cell, honouring colours the program set itself.
    pub fn resolve(&self, color: AnsiColor, custom: &Colors) -> Hsla {
        match color {
            AnsiColor::Spec(value) => from_rgb(value),
            AnsiColor::Indexed(index) => self.indexed(index, custom),
            AnsiColor::Named(name) => {
                if let Some(value) = custom[name] {
                    return from_rgb(value);
                }
                match name {
                    NamedColor::Foreground | NamedColor::BrightForeground => self.fg,
                    NamedColor::Background => self.bg,
                    NamedColor::Cursor => self.cursor,
                    NamedColor::DimForeground => self.dim_fg(),
                    NamedColor::DimBlack => self.dim[0],
                    NamedColor::DimRed => self.dim[1],
                    NamedColor::DimGreen => self.dim[2],
                    NamedColor::DimYellow => self.dim[3],
                    NamedColor::DimBlue => self.dim[4],
                    NamedColor::DimMagenta => self.dim[5],
                    NamedColor::DimCyan => self.dim[6],
                    NamedColor::DimWhite => self.dim[7],
                    other => self.named[other as usize],
                }
            }
        }
    }

    pub fn dim_fg(&self) -> Hsla {
        mix(self.fg, self.bg, 0.45)
    }

    pub fn indexed(&self, index: u8, custom: &Colors) -> Hsla {
        if let Some(value) = custom[index as usize] {
            return from_rgb(value);
        }
        if index < 16 {
            return self.named[index as usize];
        }
        if index < 232 {
            let n = index - 16;
            let levels = [0u8, 95, 135, 175, 215, 255];
            let r = levels[(n / 36) as usize];
            let g = levels[((n / 6) % 6) as usize];
            let b = levels[(n % 6) as usize];
            return from_rgb(Rgb { r, g, b });
        }
        let level = 8 + (index - 232) * 10;
        from_rgb(Rgb { r: level, g: level, b: level })
    }

    /// The red, green and blue bytes of a colour, for answering colour queries.
    pub fn rgb_bytes(color: Hsla) -> (u8, u8, u8) {
        let c = color.to_rgb();
        let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
        (byte(c.r), byte(c.g), byte(c.b))
    }

    /// A colour moved towards the background, for dim text.
    pub fn dimmed(&self, color: Hsla) -> Hsla {
        mix(color, self.bg, 0.45)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette(dark: bool) -> Palette {
        crate::theme::Scheme::find("neutral").palette(dark)
    }

    fn bytes(color: Hsla) -> (u8, u8, u8) {
        TermColors::rgb_bytes(color)
    }

    #[test]
    fn named_colours_come_from_the_palette() {
        let p = test_palette(true);
        let colors = TermColors::new(&p, p.bg);
        let custom = Colors::default();
        assert_eq!(bytes(colors.resolve(AnsiColor::Named(NamedColor::Red), &custom)), bytes(p.coral));
        assert_eq!(bytes(colors.resolve(AnsiColor::Named(NamedColor::Green), &custom)), bytes(p.leaf));
        assert_eq!(bytes(colors.resolve(AnsiColor::Named(NamedColor::Blue), &custom)), bytes(p.sky));
        assert_eq!(bytes(colors.resolve(AnsiColor::Named(NamedColor::Foreground), &custom)), bytes(p.text));
        assert_eq!(bytes(colors.resolve(AnsiColor::Named(NamedColor::Background), &custom)), bytes(p.bg));
    }

    #[test]
    fn bright_colours_are_lighter_than_normal() {
        for dark in [true, false] {
            let p = test_palette(dark);
            let colors = TermColors::new(&p, p.bg);
            assert!(colors.named(9).l > colors.named(1).l, "dark={dark}");
            assert!(colors.named(14).l > colors.named(6).l, "dark={dark}");
        }
    }

    #[test]
    fn indexed_and_true_colours() {
        let p = test_palette(true);
        let colors = TermColors::new(&p, p.bg);
        let custom = Colors::default();
        // 196 is the first cube red: 255,0,0.
        assert_eq!(bytes(colors.indexed(196, &custom)), (255, 0, 0));
        // 240 is a grey step: 8 + 8*10 = 88.
        assert_eq!(bytes(colors.indexed(240, &custom)), (88, 88, 88));
        // Indexed 1 is the named red.
        assert_eq!(bytes(colors.indexed(1, &custom)), bytes(p.coral));
        assert_eq!(bytes(colors.resolve(AnsiColor::Spec(Rgb { r: 1, g: 2, b: 3 }), &custom)), (1, 2, 3));
    }

    #[test]
    fn custom_colours_win_over_named() {
        let p = test_palette(true);
        let colors = TermColors::new(&p, p.bg);
        let mut custom = Colors::default();
        custom[NamedColor::Red] = Some(Rgb { r: 9, g: 8, b: 7 });
        assert_eq!(bytes(colors.resolve(AnsiColor::Named(NamedColor::Red), &custom)), (9, 8, 7));
    }
}
