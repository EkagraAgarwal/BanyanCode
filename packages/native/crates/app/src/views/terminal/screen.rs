//! The emulator: bytes in, styled rows out.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, Processor};
use gpui_kit::Hsla;

use super::colors::TermColors;

/// Answers a terminal query is queued here and sent back by the view.
pub enum PendingReply {
    Bytes(Vec<u8>),
    Colour(usize, Arc<dyn Fn(alacritty_terminal::vte::ansi::Rgb) -> String + Sync + Send>),
    Size(Arc<dyn Fn(WindowSize) -> String + Sync + Send>),
}

#[derive(Default)]
struct ProxyState {
    title: Option<String>,
    pending: Vec<PendingReply>,
    clipboard: Option<String>,
}

/// The event sink inside the emulator. The terminal writes query answers
/// here; the view drains them after feeding bytes.
#[derive(Clone, Default)]
pub struct Proxy {
    state: Arc<Mutex<ProxyState>>,
}

impl Proxy {
    fn drain(&self) -> (Option<String>, Vec<PendingReply>, Option<String>) {
        let mut state = self.state.locked();
        (state.title.take(), std::mem::take(&mut state.pending), state.clipboard.take())
    }
}

trait Locked {
    fn locked(&self) -> std::sync::MutexGuard<'_, ProxyState>;
}

impl Locked for Mutex<ProxyState> {
    fn locked(&self) -> std::sync::MutexGuard<'_, ProxyState> {
        self.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let mut state = self.state.locked();
        match event {
            Event::Title(title) => state.title = Some(title),
            Event::ResetTitle => state.title = None,
            Event::PtyWrite(text) => state.pending.push(PendingReply::Bytes(text.into_bytes())),
            Event::ColorRequest(index, format) => state.pending.push(PendingReply::Colour(index, format)),
            Event::TextAreaSizeRequest(format) => state.pending.push(PendingReply::Size(format)),
            Event::ClipboardStore(_, text) => state.clipboard = Some(text),
            _ => {}
        }
    }
}

/// What feeding bytes produced that the view must act on.
#[derive(Default)]
pub struct FeedOutcome {
    pub title: Option<String>,
    pub replies: Vec<PendingReply>,
    pub clipboard: Option<String>,
}

/// One run of cells with the same style.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub col: usize,
    pub cells: usize,
    pub text: String,
    pub fg: Hsla,
    pub bg: Option<Hsla>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Block,
    Beam,
    Underline,
    Hollow,
    Hidden,
}

#[derive(Clone, Debug)]
pub struct CursorInfo {
    pub col: usize,
    pub row: usize,
    pub cells: usize,
    pub kind: CursorKind,
    pub ch: String,
    pub fg: Hsla,
    pub bg: Hsla,
}

/// The visible screen, resolved to palette colours.
#[derive(Clone, Debug)]
pub struct Frame {
    pub rows: Vec<Vec<Run>>,
    pub cursor: Option<CursorInfo>,
}

/// A terminal emulator plus its scrollback.
pub struct Screen {
    term: Term<Proxy>,
    parser: Processor,
    proxy: Proxy,
}

impl Screen {
    pub fn new(cols: usize, rows: usize) -> Self {
        let proxy = Proxy::default();
        let size = TermSize::new(cols.max(1), rows.max(1));
        let config = Config { scrolling_history: 10_000, ..Config::default() };
        let term = Term::new(config, &size, proxy.clone());
        Self { term, parser: Processor::new(), proxy }
    }

    pub fn cols(&self) -> usize {
        self.term.columns()
    }

    pub fn rows(&self) -> usize {
        self.term.screen_lines()
    }

    pub fn mode(&self) -> alacritty_terminal::term::TermMode {
        *self.term.mode()
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// The cursor as a screen cell, when it is on screen.
    pub fn cursor_screen(&self) -> Option<(usize, usize)> {
        let content = self.term.renderable_content();
        let row = content.cursor.point.line.0 + content.display_offset as i32;
        if row < 0 || row as usize >= self.rows() {
            return None;
        }
        Some((content.cursor.point.column.0, row as usize))
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(TermSize::new(cols.max(1), rows.max(1)));
    }

    /// Feed output bytes. Title changes and query answers come back out.
    pub fn feed(&mut self, bytes: &[u8]) -> FeedOutcome {
        self.parser.advance(&mut self.term, bytes);
        let (title, replies, clipboard) = self.proxy.drain();
        FeedOutcome { title, replies, clipboard }
    }

    /// Scroll the view into the history (positive) or back down (negative).
    pub fn scroll_by(&mut self, lines: i32) {
        self.term.scroll_display(alacritty_terminal::grid::Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        if self.display_offset() > 0 {
            self.term.scroll_display(alacritty_terminal::grid::Scroll::Bottom);
        }
    }

    /// The grid point under a screen cell.
    pub fn point_at(&self, col: usize, row: usize) -> Point {
        let line = row as i32 - self.display_offset() as i32;
        Point::new(Line(line), Column(col.min(self.cols().saturating_sub(1))))
    }

    /// Select from an anchor to a point, the way a drag does.
    pub fn select_range(&mut self, anchor: Point, point: Point) {
        let forward = (point.line, point.column) >= (anchor.line, anchor.column);
        let (start, start_side, end_side) =
            if forward { (anchor, Side::Left, Side::Right) } else { (anchor, Side::Right, Side::Left) };
        let mut selection = Selection::new(SelectionType::Simple, start, start_side);
        selection.update(point, end_side);
        // A click with no drag still selects the cell under it.
        if point == anchor {
            selection.update(point, if forward { Side::Right } else { Side::Left });
        }
        self.term.selection = Some(selection);
    }

    /// Select a word or a line at a point (double and triple click).
    pub fn select_word(&mut self, point: Point, line: bool) {
        let ty = if line { SelectionType::Lines } else { SelectionType::Semantic };
        let mut selection = Selection::new(ty, point, Side::Left);
        selection.update(point, Side::Right);
        self.term.selection = Some(selection);
    }

    pub fn selection_text(&self) -> Option<String> {
        let text = self.term.selection_to_string()?;
        let text = text.trim_end_matches('\n');
        if text.is_empty() { None } else { Some(text.to_owned()) }
    }

    /// The visible text, one line per row.
    #[cfg(test)]
    pub fn visible_text(&self) -> String {
        let mut lines: Vec<String> = vec![String::new(); self.rows()];
        for indexed in self.term.grid().display_iter() {
            let row = indexed.point.line.0 + self.display_offset() as i32;
            if row < 0 || row as usize >= self.rows() {
                continue;
            }
            let cell = indexed.cell;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            let slot = &mut lines[row as usize];
            slot.push(ch);
        }
        lines.iter().map(|line| line.trim_end()).collect::<Vec<_>>().join("\n")
    }
}

impl Screen {
    /// Resolve the visible cells to runs of equal style.
    pub fn frame(&self, colors: &TermColors) -> Frame {
        let content = self.term.renderable_content();
        let custom: &Colors = content.colors;
        let cols = self.cols();
        let mut rows: Vec<Vec<Run>> = vec![Vec::new(); self.rows()];
        let mut cursor_cell: Option<(usize, usize, String, Hsla, Hsla)> = None;
        let selection = content.selection;

        for indexed in content.display_iter {
            let line = indexed.point.line.0;
            let row = line + content.display_offset as i32;
            if row < 0 || row as usize >= self.rows() {
                continue;
            }
            let row = row as usize;
            let col = indexed.point.column.0;
            let cell = indexed.cell;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let flags = cell.flags;
            let mut fg = colors.resolve(cell.fg, custom);
            if flags.contains(Flags::BOLD)
                && let AnsiColor::Named(name) = cell.fg
                && (name as usize) < 8
            {
                fg = colors.named(name as usize + 8);
            }
            let mut bg = colors.resolve(cell.bg, custom);
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            if flags.contains(Flags::DIM) || flags.contains(Flags::DIM_BOLD) {
                fg = colors.dimmed(fg);
            }
            let selected = selection.is_some_and(|range| {
                let point = indexed.point;
                let after_start = point.line > range.start.line
                    || point.line == range.start.line && point.column >= range.start.column;
                let before_end =
                    point.line < range.end.line || point.line == range.end.line && point.column <= range.end.column;
                after_start && before_end
            });
            if selected {
                bg = colors.selection;
            }
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            let cells = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            let run_bg = (bg != colors.bg).then_some(bg);
            push_run(
                &mut rows[row],
                Run {
                    col,
                    cells,
                    text: ch.to_string(),
                    fg,
                    bg: run_bg,
                    bold: flags.contains(Flags::BOLD),
                    italic: flags.contains(Flags::ITALIC),
                    underline: flags.intersects(Flags::ALL_UNDERLINES),
                    strike: flags.contains(Flags::STRIKEOUT),
                },
            );
            if content.cursor.point == indexed.point {
                cursor_cell = Some((col, row, ch.to_string(), fg, bg));
            }
            let _ = cols;
        }

        let cursor = match content.cursor.shape {
            CursorShape::Hidden => None,
            shape => {
                let point = content.cursor.point;
                let row = point.line.0 + content.display_offset as i32;
                if row < 0 || row as usize >= self.rows() {
                    None
                } else {
                    let (col, crow, ch, fg, bg) =
                        cursor_cell.unwrap_or((point.column.0, row as usize, " ".to_owned(), colors.fg, colors.bg));
                    let kind = match shape {
                        CursorShape::Block => CursorKind::Block,
                        CursorShape::Beam => CursorKind::Beam,
                        CursorShape::Underline => CursorKind::Underline,
                        CursorShape::HollowBlock => CursorKind::Hollow,
                        CursorShape::Hidden => CursorKind::Hidden,
                    };
                    Some(CursorInfo { col, row: crow, cells: 1, kind, ch, fg, bg })
                }
            }
        };

        Frame { rows, cursor }
    }

    /// The text of one screen row, for link picking.
    pub fn line_text(&self, row: usize) -> String {
        let line = self.point_at(0, row).line;
        let mut out = String::new();
        for col in 0..self.cols() {
            let cell = &self.term.grid()[Point::new(line, Column(col))];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            out.push(if cell.c == '\0' { ' ' } else { cell.c });
        }
        out
    }

    /// Every match of `query` in the scrollback, oldest first.
    pub fn find_all(&self, query: &str) -> Vec<FindMatch> {
        if query.is_empty() {
            return Vec::new();
        }
        let needle: Vec<char> = query.chars().map(|c| c.to_ascii_lowercase()).collect();
        let mut matches = Vec::new();
        for logical in self.logical_lines() {
            let hay: Vec<char> = logical.text.chars().map(|c| c.to_ascii_lowercase()).collect();
            if hay.len() < needle.len() {
                continue;
            }
            let mut at = 0;
            while at + needle.len() <= hay.len() {
                if hay[at..at + needle.len()] == needle[..] {
                    if let Some((line, col)) = logical.at(at) {
                        matches.push(FindMatch { line, col, len: needle.len() });
                    }
                    at += needle.len().max(1);
                } else {
                    at += 1;
                }
            }
        }
        matches
    }

    /// Select a find result and scroll it into view.
    pub fn reveal(&mut self, found: &FindMatch) {
        let mut selection =
            Selection::new(SelectionType::Simple, Point::new(found.line, Column(found.col)), Side::Left);
        selection.update(Point::new(found.line, Column(found.col + found.len.saturating_sub(1))), Side::Right);
        self.term.selection = Some(selection);
        let top = -(self.display_offset() as i32);
        let bottom = top + self.rows() as i32 - 1;
        let line = found.line.0;
        if line < top {
            self.scroll_by(top - line);
        } else if line > bottom {
            self.scroll_by(bottom - line);
        }
    }

    fn logical_lines(&self) -> Vec<LogicalLine> {
        let grid = self.term.grid();
        let first = -(grid.history_size() as i32);
        let last = self.term.total_lines() as i32 + first - 1;
        let mut out: Vec<LogicalLine> = Vec::new();
        let mut current = LogicalLine::default();
        let mut line_no = first;
        while line_no <= last {
            let line = Line(line_no);
            let mut wrapped = false;
            for col in 0..self.cols() {
                let cell = &grid[Point::new(line, Column(col))];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                current.points.push((line, col));
                current.text.push(if cell.c == '\0' { ' ' } else { cell.c });
                wrapped = cell.flags.contains(Flags::WRAPLINE);
            }
            if !wrapped {
                out.push(std::mem::take(&mut current));
            }
            line_no += 1;
        }
        if !current.text.is_empty() {
            out.push(current);
        }
        out
    }
}

fn push_run(row: &mut Vec<Run>, run: Run) {
    if let Some(last) = row.last_mut()
        && last.fg == run.fg
        && last.bg == run.bg
        && last.bold == run.bold
        && last.italic == run.italic
        && last.underline == run.underline
        && last.strike == run.strike
        && last.col + last.cells == run.col
    {
        last.text.push_str(&run.text);
        last.cells += run.cells;
        return;
    }
    row.push(run);
}

/// One match in the scrollback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindMatch {
    pub line: Line,
    pub col: usize,
    pub len: usize,
}

#[derive(Default)]
struct LogicalLine {
    text: String,
    points: Vec<(Line, usize)>,
}

impl LogicalLine {
    fn at(&self, char_index: usize) -> Option<(Line, usize)> {
        self.points.get(char_index).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::rgb;

    fn palette(dark: bool) -> crate::theme::Palette {
        crate::theme::Scheme::find("neutral").palette(dark)
    }

    fn screen(cols: usize, rows: usize, bytes: &[u8]) -> Screen {
        let mut screen = Screen::new(cols, rows);
        screen.feed(bytes);
        screen
    }

    #[test]
    fn recorded_stream() {
        // Colours, wrapping, a wide character and the alternate screen.
        let mut s = screen(10, 4, b"hello\x1b[31mRED\x1b[0m\r\n0123456789ABCDE\x1b[4;1H\xe4\xb8\xadX");
        let text = s.visible_text();
        assert!(text.contains("helloRED"), "{text}");
        assert!(text.contains("0123456789"), "{text}");
        assert!(text.contains("ABCDE"), "{text}");
        let frame = s.frame(&TermColors::new(&palette(true), rgb(0x101010).into()));
        assert!(frame.rows[3].iter().any(|run| run.text.contains('\u{4e2d}')), "{frame:?}");
        // The red run carries the coral colour.
        let red = frame.rows[0].iter().find(|run| run.text.contains("RED")).unwrap();
        assert_eq!(red.fg, palette(true).coral);
        // Enter and leave the alternate screen: its content does not stay.
        s.feed(b"\x1b[?1049hALTSCREEN");
        assert!(s.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN));
        s.feed(b"\x1b[?1049l");
        let text = s.visible_text();
        assert!(text.contains("helloRED"), "{text}");
        assert!(!text.contains("ALTSCREEN"), "{text}");
    }

    #[test]
    fn scroll_and_find() {
        let mut src = String::new();
        for i in 0..30 {
            src.push_str(&format!("line{i} needle\r\n"));
        }
        let mut s = screen(20, 5, src.as_bytes());
        s.scroll_by(3);
        assert_eq!(s.display_offset(), 3);
        s.scroll_to_bottom();
        assert_eq!(s.display_offset(), 0);
        let found = s.find_all("NEEDLE");
        assert_eq!(found.len(), 30);
        s.reveal(&found[0]);
        assert!(s.display_offset() > 0);
        let selected = s.selection_text().unwrap_or_default();
        assert!(selected.contains("needle"), "{selected}");
    }

    #[test]
    fn selection_to_text() {
        let mut s = screen(10, 3, b"abcdef\r\nghijkl");
        s.select_range(s.point_at(1, 0), s.point_at(3, 0));
        assert_eq!(s.selection_text().as_deref(), Some("bcd"));
        s.select_word(s.point_at(2, 1), false);
        let word = s.selection_text().unwrap_or_default();
        assert!(word.contains("ghijkl") || word.contains("hijkl"), "{word}");
        s.term.selection = None;
        assert_eq!(s.selection_text(), None);
    }

    #[test]
    fn long_output_rows_stay_contiguous() {
        // Twenty thousand lines, past the scrollback cap: the visible rows
        // must stay a contiguous slice, at the bottom and scrolled up.
        let mut src = String::new();
        for i in 1..=20_000 {
            src.push_str(&format!("L{i}\r\n"));
        }
        src.push_str("TAIL\r\n$ ");
        let s = screen(20, 10, src.as_bytes());
        let row_text = |s: &Screen| -> Vec<String> {
            s.frame(&TermColors::new(&palette(true), rgb(0x101010).into()))
                .rows
                .iter()
                .map(|row| {
                    let mut line = String::new();
                    for run in row {
                        while line.chars().count() < run.col {
                            line.push(' ');
                        }
                        line.push_str(&run.text);
                    }
                    line.trim_end().to_owned()
                })
                .collect()
        };
        let assert_contiguous = |rows: &[String]| {
            let nums: Vec<i64> =
                rows.iter().filter_map(|row| row.strip_prefix('L').and_then(|n| n.trim().parse().ok())).collect();
            for pair in nums.windows(2) {
                assert_eq!(pair[1], pair[0] + 1, "rows not contiguous: {rows:?}");
            }
            assert!(!nums.is_empty(), "no numbered rows: {rows:?}");
        };
        let rows = row_text(&s);
        assert_contiguous(&rows);
        assert_eq!(rows[rows.len() - 1], "$");
        assert_eq!(s.visible_text().lines().last().unwrap(), "$");

        let mut s = s;
        s.scroll_by(5);
        assert_eq!(s.display_offset(), 5);
        let rows = row_text(&s);
        assert_contiguous(&rows);
        assert_contiguous(&s.visible_text().lines().map(str::to_owned).collect::<Vec<_>>());
        s.scroll_to_bottom();
        assert_eq!(row_text(&s).last().unwrap(), "$");
    }
}
