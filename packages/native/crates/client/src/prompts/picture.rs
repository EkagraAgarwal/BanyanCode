//! Marks on a screenshot, and the words that say where each one is.
//!
//! Places are shares of the picture from its top left corner, so they hold at any size.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::Folders;

/// Smaller than this, in shares of the picture, a drag was only a press.
const LEAST: f32 = 0.006;
/// How near an edge a press has to be to take hold of an arrow.
const NEAR: f32 = 0.015;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
}

pub fn spot(x: f32, y: f32) -> Spot {
    let inside = |at: f32| if at.is_finite() { at.clamp(0., 1.) } else { 0. };
    Spot { x: inside(x), y: inside(y) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Box,
    Arrow,
}

/// A box between two corners, or an arrow from the first spot to the second.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub tool: Tool,
    pub from: Spot,
    pub to: Spot,
    pub note: String,
}

impl Mark {
    /// What a drag draws, or `None` when it hardly moved.
    pub fn drawn(tool: Tool, from: Spot, to: Spot) -> Option<Self> {
        let (wide, high) = ((to.x - from.x).abs(), (to.y - from.y).abs());
        let enough = match tool {
            Tool::Box => wide >= LEAST && high >= LEAST,
            Tool::Arrow => wide >= LEAST || high >= LEAST,
        };
        let (from, to) = match tool {
            Tool::Box => (spot(from.x.min(to.x), from.y.min(to.y)), spot(from.x.max(to.x), from.y.max(to.y))),
            Tool::Arrow => (from, to),
        };
        enough.then(|| Self { tool, from, to, note: String::new() })
    }

    fn holds(&self, at: Spot) -> bool {
        if self.tool == Tool::Box {
            return (self.from.x..=self.to.x).contains(&at.x) && (self.from.y..=self.to.y).contains(&at.y);
        }
        let (dx, dy) = (self.to.x - self.from.x, self.to.y - self.from.y);
        let long = dx * dx + dy * dy;
        let along = if long > 0. {
            (((at.x - self.from.x) * dx + (at.y - self.from.y) * dy) / long).clamp(0., 1.)
        } else {
            0.
        };
        let (off_x, off_y) = (self.from.x + dx * along - at.x, self.from.y + dy * along - at.y);
        off_x.hypot(off_y) <= NEAR
    }

    fn area(&self) -> f32 {
        if self.tool == Tool::Arrow {
            return 0.;
        }
        (self.to.x - self.from.x) * (self.to.y - self.from.y)
    }

    /// The mark moved as far as the picture goes.
    pub fn moved(&self, dx: f32, dy: f32) -> Self {
        let room = |a: f32, b: f32, by: f32| by.clamp(-a.min(b), 1. - a.max(b));
        let (dx, dy) = (room(self.from.x, self.to.x, dx), room(self.from.y, self.to.y, dy));
        Self {
            from: spot(self.from.x + dx, self.from.y + dy),
            to: spot(self.to.x + dx, self.to.y + dy),
            ..self.clone()
        }
    }

    /// "Box at 62% across, 14% down, 20% wide, 5% high, near the top right".
    fn place(&self, size: Option<(u32, u32)>) -> String {
        let percent = |share: f32| format!("{}%", (share * 100.).round() as i32);
        match self.tool {
            Tool::Box => {
                let (wide, high) = (self.to.x - self.from.x, self.to.y - self.from.y);
                let middle = spot(self.from.x + wide / 2., self.from.y + high / 2.);
                let mut out = format!(
                    "Box at {} across, {} down, {} wide, {} high, {}",
                    percent(self.from.x),
                    percent(self.from.y),
                    percent(wide),
                    percent(high),
                    region(middle),
                );
                if let Some((w, h)) = size {
                    let pixel = |share: f32, whole: u32| (share * whole as f32).round() as u32;
                    let _ = write!(
                        out,
                        " (pixels {}, {} to {}, {})",
                        pixel(self.from.x, w),
                        pixel(self.from.y, h),
                        pixel(self.to.x, w),
                        pixel(self.to.y, h),
                    );
                }
                out
            }
            Tool::Arrow => format!(
                "Arrow to {} across, {} down, {}, starting at {} across, {} down",
                percent(self.to.x),
                percent(self.to.y),
                region(self.to),
                percent(self.from.x),
                percent(self.from.y),
            ),
        }
    }
}

fn region(at: Spot) -> &'static str {
    let zone = |at: f32| if at < 0.34 { 0 } else { 1 + usize::from(at > 0.66) };
    match (zone(at.y), zone(at.x)) {
        (0, 0) => "near the top left",
        (0, 1) => "near the top",
        (0, _) => "near the top right",
        (1, 0) => "on the left",
        (1, 1) => "in the middle",
        (1, _) => "on the right",
        (_, 0) => "near the bottom left",
        (_, 1) => "near the bottom",
        _ => "near the bottom right",
    }
}

/// The mark under a spot. A small one wins over the big one it lies in.
pub fn hit(marks: &[Mark], at: Spot) -> Option<usize> {
    (0..marks.len()).filter(|&ix| marks[ix].holds(at)).min_by(|&a, &b| marks[a].area().total_cmp(&marks[b].area()))
}

/// The path as the agent can open it: relative and with forward slashes when it is inside the project.
pub fn mention(path: &Path, directory: &str) -> String {
    let inside = (!directory.is_empty()).then(|| path.strip_prefix(directory).ok()).flatten();
    let shown = inside.unwrap_or(path).to_string_lossy();
    if inside.is_some() { shown.replace('\\', "/") } else { shown.into_owned() }
}

/// The marks in words, with the picture mentioned so the agent can open it.
pub fn passage(mention: &str, size: Option<(u32, u32)>, marks: &[Mark]) -> String {
    let mut out = if mention.contains(char::is_whitespace) {
        format!("Look at the picture @\"{mention}\"")
    } else {
        format!("Look at the picture @{mention}")
    };
    if let Some((wide, high)) = size {
        let _ = write!(out, " ({wide} by {high} pixels)");
    }
    out.push('.');
    if marks.is_empty() {
        return out;
    }
    let these = if marks.len() == 1 { "one spot in it".to_owned() } else { format!("{} spots in it", marks.len()) };
    let _ = write!(
        out,
        " I mean {these}. The marks are not drawn in the file; places count from its top left corner.\n"
    );
    for (ix, mark) in marks.iter().enumerate() {
        let note = mark.note.split_whitespace().collect::<Vec<_>>().join(" ");
        let colon = if note.is_empty() { "." } else { ": " };
        let _ = write!(out, "\n{}. {}{colon}{note}", ix + 1, mark.place(size));
    }
    out
}

/// A name for a pasted picture that no other has. The number is the time in milliseconds.
pub fn pasted(folders: &Folders, millis: u128, extension: &str) -> PathBuf {
    folders.shared.join("pictures").join(format!("pasted-{millis}.{extension}"))
}

/// The picture formats the app can show, by file extension.
pub const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

/// The extension in small letters when the app can show such a file.
pub fn extension(path: &Path) -> Option<&'static str> {
    let own = path.extension()?.to_str()?.to_lowercase();
    EXTENSIONS.into_iter().find(|known| *known == own)
}

/// A plain picture of a settings page, because the demo has no screenshots. An uncompressed bitmap.
pub fn sample() -> Vec<u8> {
    const WIDE: u32 = 960;
    const HIGH: u32 = 540;
    type Block = (u32, u32, u32, u32, [u8; 3]);
    let (dark, line, text, button) = ([52, 58, 64], [222, 224, 228], [150, 154, 160], [60, 110, 200]);
    let mut blocks: Vec<Block> = vec![
        (0, 0, WIDE, 56, dark),
        (24, 20, 120, 16, [235, 236, 238]),
        (0, 56, 200, HIGH - 56, [240, 241, 243]),
        (240, 92, 220, 22, dark),
        (884, 92, 76, 34, button),
    ];
    blocks.extend((0..6).map(|ix| (24, 92 + ix * 40, 90 + ix * 37 % 60, 12, text)));
    for ix in 0..4 {
        let y = 160 + ix * 84;
        blocks.extend([(240, y + 60, 680, 1, line), (240, y, 180, 14, dark), (240, y + 24, 340, 10, text)]);
        blocks.push((868, y + 4, 52, 26, if ix == 1 { [200, 202, 206] } else { button }));
    }
    let row = WIDE * 3;
    let size = 54 + row * HIGH;
    let mut out = Vec::with_capacity(size as usize);
    out.extend(b"BM");
    out.extend(size.to_le_bytes());
    out.extend([0; 4]);
    for part in [54, 40, WIDE, HIGH, 1 | 24 << 16, 0, row * HIGH, 2835, 2835, 0, 0] {
        out.extend(part.to_le_bytes());
    }
    // Rows go from the bottom up, and colours are blue, green, red.
    for y in (0..HIGH).rev() {
        for x in 0..WIDE {
            let inside = |b: &&Block| x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3;
            let [r, g, b] = blocks.iter().rev().find(inside).map_or([252, 252, 253], |block| block.4);
            out.extend([b, g, r]);
        }
    }
    out
}
