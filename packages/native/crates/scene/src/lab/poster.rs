//! One session as a sheet to print or share: its tree, who grew each limb, and the numbers.

use super::sheet::{
    Align, Area, Bar, Ink, Rgb, Sheet, Type, area, coarse, figure_row, legend, shoot, shown, width, worth, wrap,
};
use crate::math::{V2, v2};
use crate::tree::{Tone, Tree, Voxels};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// A3 upright.
    #[default]
    Portrait,
    /// 1200 by 630, the size link previews use.
    Card,
}

/// The caption of one limb. The first belongs to the trunk.
#[derive(Clone, Debug, PartialEq)]
pub struct Caption {
    pub name: String,
    pub note: String,
}

/// Everything the poster says, in words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Copy {
    pub title: Option<String>,
    pub project: String,
    pub date: String,
    pub figures: Vec<(String, String)>,
    pub bars: Vec<Bar>,
    /// One per limb of the tree, in the same order.
    pub captions: Vec<Caption>,
    pub models: String,
    pub notes: Vec<String>,
}

pub struct Poster<'a> {
    pub copy: &'a Copy,
    pub ink: Ink,
    pub wood: Rgb,
    pub tree: &'a Tree,
    /// The moment to draw, on the tree's clock.
    pub time: f32,
    /// How far the tree is turned and tilted, radians.
    pub turn: V2,
    pub color: &'a dyn Fn(&Tone) -> Rgb,
}

/// Captions that still leave the tree most of the page. The rest are counted.
const PORTRAIT_CAPTIONS: usize = 16;
const CARD_CAPTIONS: usize = 6;

impl Poster<'_> {
    pub fn sheet(&self, format: Format) -> Sheet {
        let size = match format {
            Format::Portrait => v2(1188.0, 1680.0),
            Format::Card => v2(1200.0, 630.0),
        };
        let label = match &self.copy.title {
            Some(title) => format!("{title}: a coding session drawn as a tree of cubes"),
            None => "A coding session drawn as a tree of cubes".to_owned(),
        };
        let mut sheet = Sheet::new(size, label, self.ink.bg);
        match format {
            Format::Portrait => {
                sheet.print = Some(v2(297.0, 420.0));
                self.portrait(&mut sheet);
            }
            Format::Card => self.card(&mut sheet),
        }
        sheet
    }

    fn style(&self, size: f32, weight: u16, color: Rgb) -> Type {
        Type { size, weight, color, align: Align::Start }
    }

    fn portrait(&self, sheet: &mut Sheet) {
        const SIDE: f32 = 84.0;
        let (ink, copy) = (self.ink, self.copy);
        let wide = sheet.size.x - SIDE * 2.0;
        let small = self.style(20.0, 500, ink.muted);
        let date = Type { align: Align::End, ..small };
        let dated = width(&copy.date, date);
        sheet.line(v2(SIDE, 92.0), wide - dated - 24.0, &copy.project, self.style(20.0, 700, ink.text));
        sheet.text(v2(SIDE + wide, 92.0), copy.date.clone(), date);
        sheet.fill(area(SIDE, 112.0, wide, 2.0), ink.text);
        let mut top = 128.0;
        if let Some(title) = &copy.title {
            let style = self.style(62.0, 700, ink.text);
            for line in wrap(title, style, wide, 2) {
                sheet.text(v2(SIDE, top + 66.0), line, style);
                top += 70.0;
            }
            top += 12.0;
        }

        // From the foot of the page up, so the tree gets all the room that is left.
        let mut y = sheet.size.y - 64.0;
        let foot = self.style(16.0, 400, ink.faint);
        for note in copy.notes.iter().rev() {
            sheet.line(v2(SIDE, y), wide, note, foot);
            y -= 24.0;
        }
        if !copy.models.is_empty() {
            sheet.line(v2(SIDE, y), wide, &copy.models, self.style(16.0, 500, ink.muted));
            y -= 24.0;
        }
        y -= copy.figures.len().div_ceil(4) as f32 * figure_row(42.0) + 4.0;
        sheet.figures(area(SIDE, y, wide, 0.0), 4, 42.0, &copy.figures, ink);
        if !copy.bars.is_empty() {
            y -= copy.bars.len() as f32 * 34.0 + 54.0;
            self.bars(sheet, area(SIDE, y, wide, 0.0));
        }
        let shown = copy.captions.len().min(PORTRAIT_CAPTIONS);
        let more = copy.captions.len() - shown;
        y -= shown.div_ceil(2) as f32 * 54.0 + if more > 0 { 28.0 } else { 0.0 } + 26.0;
        self.captions(sheet, area(SIDE, y, wide, 0.0), shown, 54.0);
        self.tree(sheet, area(SIDE - 30.0, top + 22.0, wide + 60.0, y - top - 58.0), 30.0);
    }

    fn card(&self, sheet: &mut Sheet) {
        const SIDE: f32 = 52.0;
        let (ink, copy) = (self.ink, self.copy);
        let (left, wide) = (694.0, sheet.size.x - SIDE - 694.0);
        sheet.line(v2(left, 70.0), wide, &copy.project, self.style(19.0, 700, ink.text));
        sheet.line(v2(left, 96.0), wide, &copy.date, self.style(17.0, 400, ink.muted));
        let mut y = 112.0;
        if let Some(title) = &copy.title {
            let style = self.style(40.0, 700, ink.text);
            for line in wrap(title, style, wide, 3) {
                sheet.text(v2(left, y + 44.0), line, style);
                y += 47.0;
            }
        }
        let figures = sheet.size.y - SIDE - copy.figures.len().div_ceil(3) as f32 * figure_row(30.0) + 12.0;
        sheet.figures(area(left, figures, wide, 0.0), 3, 30.0, &copy.figures, ink);
        sheet.cells(area(left, y + 26.0, wide, figures - y - 46.0), &copy.bars, ink);

        let shown = copy.captions.len().min(CARD_CAPTIONS);
        let more = copy.captions.len() - shown;
        let captions = shown.div_ceil(2) as f32 * 40.0 + if more > 0 { 24.0 } else { 0.0 };
        let foot = sheet.size.y - SIDE - captions;
        self.captions(sheet, area(SIDE, foot, 590.0, 0.0), shown, 40.0);
        self.tree(sheet, area(SIDE - 24.0, 32.0, 638.0, foot - 56.0), 24.0);
    }

    /// The tree with a number at the tip of every limb that has a caption.
    fn tree(&self, sheet: &mut Sheet, room: Area, inset: f32) {
        let inner = area(room.at.x + inset, room.at.y, room.size.x - inset * 2.0, room.size.y.max(80.0));
        let shot = shoot(&mut Voxels::default(), self.tree, self.time, self.turn, inner);
        let corners: Vec<_> = shot.faces.iter().map(|face| (face.corners, 0)).collect();
        let seen = shown(&corners, sheet.size);
        for (face, _) in shot.faces.iter().zip(seen).filter(|(_, seen)| *seen) {
            sheet.face(face.corners, (self.color)(&coarse(&face.tone)));
        }
        let side = if sheet.print.is_some() { 32.0 } else { 24.0 };
        for tag in shot.tags.iter().filter(|tag| tag.limb < self.copy.captions.len()) {
            let low = v2(room.at.x, room.at.y);
            let high = low + room.size - v2(side, side);
            let at = tag.anchor + v2(tag.side * side * 0.7 - side * 0.5, -side * 0.5);
            sheet.badge(v2(at.x.clamp(low.x, high.x), at.y.clamp(low.y, high.y)), side, tag.limb, self.ink);
        }
    }

    fn captions(&self, sheet: &mut Sheet, room: Area, shown: usize, row: f32) {
        let captions = &self.copy.captions;
        let (side, rows) = (row * 0.6, shown.div_ceil(2));
        let column = room.size.x / 2.0;
        for (ix, caption) in captions.iter().take(shown).enumerate() {
            let at = room.at + v2((ix / rows.max(1)) as f32 * column, (ix % rows.max(1)) as f32 * row);
            match ix {
                0 => sheet.cube(at + v2(side * 0.08, side * 0.04), side * 0.84, self.wood),
                _ => sheet.badge(at, side, ix, self.ink),
            }
            let (x, wide) = (at.x + side + 12.0, column - side - 36.0);
            sheet.line(v2(x, at.y + row * 0.27), wide, &caption.name, self.style(row * 0.35, 600, self.ink.text));
            sheet.line(v2(x, at.y + row * 0.64), wide, &caption.note, self.style(row * 0.3, 400, self.ink.muted));
        }
        if captions.len() > shown {
            let text = format!("and {} more agents", captions.len() - shown);
            let y = room.at.y + rows as f32 * row + 16.0;
            sheet.text(v2(room.at.x, y), text, self.style(row * 0.3, 400, self.ink.muted));
        }
    }

    /// One row of cubes per kind of step.
    fn bars(&self, sheet: &mut Sheet, room: Area) {
        const LABEL: f32 = 150.0;
        const STEP: f32 = 24.0;
        let ink = self.ink;
        let most = self.copy.bars.iter().map(|bar| bar.count).max().unwrap_or(1);
        let places = ((room.size.x - LABEL - 80.0) / STEP) as usize;
        let each = worth(most, places);
        sheet.fill(area(room.at.x, room.at.y - 6.0, room.size.x, 1.0), ink.line);
        sheet.text(room.at + v2(0.0, 24.0), legend(each), self.style(16.0, 400, ink.faint));
        for (ix, bar) in self.copy.bars.iter().enumerate() {
            let at = room.at + v2(0.0, 40.0 + ix as f32 * 34.0);
            sheet.text(at + v2(0.0, 20.0), bar.name.clone(), self.style(18.0, 500, ink.text));
            let cubes = bar.count.div_ceil(each);
            for cube in 0..cubes {
                sheet.cube(at + v2(LABEL + cube as f32 * STEP, 3.0), 21.0, bar.color);
            }
            let end = at + v2(LABEL + cubes as f32 * STEP + 8.0, 20.0);
            sheet.text(end, bar.count.to_string(), self.style(18.0, 400, ink.muted));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::sheet::tests::{check, sample};
    use super::super::sheet::{Mark, hex, shade};
    use super::*;

    const INK: Ink = Ink {
        bg: [20, 20, 20],
        raised: [30, 30, 30],
        line: [60, 60, 60],
        text: [240, 240, 240],
        muted: [180, 180, 180],
        faint: [120, 120, 120],
    };

    fn copy(agents: usize, steps: usize) -> Copy {
        Copy {
            title: Some("Fix <T> & \"quotes\" in the parser that nobody dared to touch for many years".into()),
            project: "harbor".into(),
            date: "28 Dec 2026, 18:05 UTC".into(),
            figures: [("3h 05m", "from start to end"), ("+12,345 \u{2212}6,789", "lines edited"), ("$1.42", "cost")]
                .iter()
                .cycle()
                .take(7)
                .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
                .collect(),
            bars: (0..6)
                .map(|ix| Bar {
                    name: format!("Kind {ix}"),
                    count: steps + ix,
                    ticks: Vec::new(),
                    color: [ix as u8 * 9, 99, 150],
                })
                .collect(),
            captions: (0..agents)
                .map(|ix| Caption { name: format!("Agent number {ix}"), note: "coder, 12 steps".into() })
                .collect(),
            models: "Models: one, two".into(),
            notes: vec!["A note.".into()],
        }
    }

    fn draw(copy: &Copy, format: Format) -> Sheet {
        let color = |tone: &Tone| [(tone.light * 100.0) as u8, 80, 40];
        let tree = sample();
        let turn = v2(0.0, 0.0);
        Poster { copy, ink: INK, wood: [90, 70, 50], tree: &tree, time: 1e4, turn, color: &color }.sheet(format)
    }

    fn texts(sheet: &Sheet) -> Vec<(V2, String, Type)> {
        let text = |mark: &Mark| match mark {
            Mark::Text { at, text, style } => Some((*at, text.clone(), *style)),
            Mark::Face { .. } => None,
        };
        sheet.pieces.iter().filter_map(|piece| text(&piece.mark)).collect()
    }

    #[test]
    fn both_formats_are_small_well_formed_and_say_the_numbers() {
        let copy = copy(3, 9);
        for format in [Format::Portrait, Format::Card] {
            let sheet = draw(&copy, format);
            let svg = sheet.svg();
            check(&svg);
            assert!(svg.len() < 500_000, "{}", svg.len());
            assert!(svg.contains("Fix &lt;T&gt; &amp; &quot;quotes&quot;"));
            let texts = texts(&sheet);
            for (value, label) in &copy.figures {
                assert!(
                    texts.iter().any(|(_, text, _)| text == value) && texts.iter().any(|(_, text, _)| text == label)
                );
            }
            assert!(texts.iter().any(|(_, text, _)| text == "Agent number 2"));
        }
    }

    #[test]
    fn every_step_has_its_cube() {
        let copy = copy(3, 9);
        let svg = draw(&copy, Format::Portrait).svg();
        for bar in &copy.bars {
            let top = hex(shade(bar.color, 1.12));
            assert_eq!(svg.matches(&format!("fill=\"{top}\"")).count(), bar.count, "{}", bar.name);
        }
    }

    #[test]
    fn nothing_leaves_the_page_and_no_text_covers_another() {
        for (agents, steps) in [(1, 1), (3, 9), (40, 900), (7, 60)] {
            for format in [Format::Portrait, Format::Card] {
                let sheet = draw(&copy(agents, steps), format);
                let boxes: Vec<_> = texts(&sheet)
                    .into_iter()
                    .map(|(at, text, style)| {
                        let wide = width(&text, style);
                        let left = match style.align {
                            Align::Start => at.x,
                            Align::Middle => at.x - wide / 2.0,
                            Align::End => at.x - wide,
                        };
                        (left, at.y - style.size * 0.75, left + wide, at.y + style.size * 0.2, text)
                    })
                    .collect();
                for (ix, a) in boxes.iter().enumerate() {
                    assert!(a.0 >= 0.0 && a.1 >= 0.0 && a.2 <= sheet.size.x && a.3 <= sheet.size.y, "{a:?}");
                    for b in &boxes[ix + 1..] {
                        let apart = a.2 <= b.0 || b.2 <= a.0 || a.3 <= b.1 || b.3 <= a.1;
                        assert!(apart, "{format:?} {agents} {steps}: {a:?} {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_hidden_title_is_nowhere_in_the_file() {
        let copy = Copy { title: None, ..copy(3, 9) };
        let svg = draw(&copy, Format::Card).svg();
        assert!(!svg.contains("quotes"));
        check(&svg);
    }
}
