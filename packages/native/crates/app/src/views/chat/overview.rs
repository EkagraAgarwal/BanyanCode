//! The whole chat as a slim strip beside it: a mark for every message and step.
//!
//! It takes the place of the scroll bar. The marks near the pointer grow, so one step out of
//! thousands can still be picked, and a card says what it is.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use banyan_client::ToolKind;
use banyan_scene::anim::Follow;
use gpui_kit::component::{StyledExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, HitboxBehavior, Hsla, ListOffset, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Window, canvas, div, fill, point, px, size,
};

use super::Chat;
use super::transcript::{Item, Kind, Row, Tone, group_label};
use crate::settings::Settings;
use crate::theme::Palette;
use crate::words;

pub const WIDTH: f32 = 22.0;
/// How tall one line is on the strip while the chat is short enough for it.
const UNIT: f32 = 3.0;
/// How far around the pointer marks grow.
const REACH: f32 = 90.0;
/// The lens stays while the pointer is this near its middle. So moving there picks from grown marks, and
/// a pixel stands for few rows.
const STILL: f32 = 36.0;
/// How far lines of an answer reach, in turn.
const LENGTHS: [f32; 7] = [1.0, 0.85, 0.95, 0.6, 0.9, 1.0, 0.45];
const CARD: f32 = 270.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Quiet,
    Thought,
    Step(ToolKind),
    Words,
    Agent,
    Prompt,
    Failed,
}

impl Look {
    /// Which mark stays when several fall on the same pixel.
    fn rank(self) -> u8 {
        match self {
            Self::Quiet => 0,
            Self::Thought => 1,
            Self::Step(_) => 2,
            Self::Words => 3,
            Self::Agent => 4,
            Self::Prompt => 5,
            Self::Failed => 6,
        }
    }

    /// Its colour and how much of the strip's width it takes.
    fn paint(self, p: Palette) -> (Hsla, f32) {
        match self {
            Self::Quiet => (p.line_strong, 0.2),
            Self::Thought => (p.line_strong, 0.4),
            Self::Step(kind) => (p.tool(kind).opacity(0.75), 0.4),
            Self::Words => (p.muted.opacity(0.5), 1.0),
            Self::Agent => (p.moss, 0.75),
            Self::Prompt => (p.text.opacity(0.75), 1.0),
            Self::Failed => (p.coral, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    look: Look,
    /// Where it starts, in lines from the top of the chat, and how many it takes.
    start: f32,
    lines: f32,
}

/// Where rows were drawn in this frame, by row. The list measures only the rows it shows.
type Seen = Rc<RefCell<Vec<(usize, Bounds<Pixels>)>>>;

pub(super) struct Overview {
    marks: Rc<Vec<Mark>>,
    seen: Seen,
    /// Where the pointer is on the strip, and whether it is held down there.
    pointer: Option<f32>,
    held: bool,
    /// The middle of the lens and how far it is open.
    middle: f32,
    lens: Follow,
    last: Instant,
    height: f32,
}

impl Default for Overview {
    fn default() -> Self {
        Self {
            marks: Rc::default(),
            seen: Rc::default(),
            pointer: None,
            held: false,
            middle: 0.0,
            lens: Follow::at(0.0),
            last: Instant::now(),
            height: 0.0,
        }
    }
}

impl Overview {
    pub fn read(&mut self, rows: &[Row]) {
        self.marks = Rc::new(marks(rows));
    }

    /// Notes where a row is drawn, for the frame around what is in view.
    pub fn note(&self, ix: usize, row: AnyElement) -> AnyElement {
        let seen = self.seen.clone();
        let here = canvas(move |bounds, _, _| seen.borrow_mut().push((ix, bounds)), |_, _, _, _| {});
        div().relative().w_full().child(row).child(here.absolute().size_full()).into_any_element()
    }
}

/// How lines of the chat map to the strip. `lens` is how much marks at `middle` grow, zero for not at all.
#[derive(Clone, Copy, Debug)]
struct Scale {
    height: f32,
    unit: f32,
    middle: f32,
    lens: f32,
}

impl Scale {
    fn new(total: f32, height: f32, middle: f32, lens: f32) -> Self {
        let unit = UNIT.min(height / total.max(1.0));
        // Marks that already have their full height need no lens.
        Self { height, unit, middle: middle.clamp(0.0, height), lens: lens * (UNIT / unit.max(0.001) - 1.0).min(6.0) }
    }

    /// The middle keeps its place and so does everything out of reach. In between, lines spread out.
    fn y(self, line: f32) -> f32 {
        let y = line * self.unit;
        let (away, reach) = self.reach(y);
        if away.abs() >= reach || self.lens <= 0.0 {
            return y;
        }
        let part = away.abs() / reach;
        self.middle + away.signum() * reach * (self.lens + 1.0) * part / (self.lens * part + 1.0)
    }

    fn line(self, y: f32) -> f32 {
        let (away, reach) = self.reach(y);
        if away.abs() >= reach || self.lens <= 0.0 {
            return y / self.unit;
        }
        let part = away.abs() / reach;
        (self.middle + away.signum() * reach * part / (self.lens + 1.0 - self.lens * part)) / self.unit
    }

    fn reach(self, y: f32) -> (f32, f32) {
        let away = y - self.middle;
        let room = if away < 0.0 { self.middle } else { self.height - self.middle };
        (away, REACH.min(room))
    }
}

fn marks(rows: &[Row]) -> Vec<Mark> {
    let mut start = 0.0;
    rows.iter()
        .map(|row| {
            let (look, lines) = weigh(row);
            let mark = Mark { look, start, lines };
            start += lines;
            mark
        })
        .collect()
}

/// What a row looks like and about how many lines it takes. Close is enough: its real height is known only once drawn.
fn weigh(row: &Row) -> (Look, f32) {
    let long = |text: &str, most: f32| (text.len() as f32 / 70.0).ceil().clamp(1.0, most);
    let toned = |tone: Tone| if tone == Tone::Error { Look::Failed } else { Look::Quiet };
    match &row.kind {
        Kind::Group(_) => (Look::Step(ToolKind::Read), 1.0),
        Kind::End { tone, .. } => (toned(*tone), 1.5),
        Kind::One(item) => match &**item {
            Item::User { text, .. } => (Look::Prompt, long(text, 8.0) + 1.0),
            Item::Brief { .. } => (Look::Prompt, 2.0),
            Item::Text { text, .. } => (Look::Words, long(text, 24.0)),
            Item::Thought { .. } => (Look::Thought, 1.0),
            Item::Tool(call) if call.failed.is_some() => (Look::Failed, 1.5),
            Item::Tool(call) => (Look::Step(call.kind), 1.0),
            Item::Agent(_) => (Look::Agent, 2.0),
            Item::Note { tone, .. } => (toned(*tone), 1.0),
        },
    }
}

/// Who a row is from and what it says, for the card.
fn told(row: &Row) -> (SharedString, SharedString) {
    let start = |text: &str| SharedString::from(text.trim().chars().take(240).collect::<String>());
    match &row.kind {
        Kind::Group(items) => (group_label(items).into(), SharedString::default()),
        Kind::End { text, .. } => ("End of the turn".into(), text.clone()),
        Kind::One(item) => match &**item {
            Item::User { text, .. } => ("You".into(), start(text)),
            Item::Brief { title, text } => (title.clone(), start(text)),
            Item::Text { text, .. } => ("Answer".into(), start(text)),
            Item::Thought { text, .. } => ("Thinking".into(), start(text)),
            Item::Tool(call) => {
                (format!("{} {}", call.verb, call.target).into(), call.failed.as_deref().map(start).unwrap_or_default())
            }
            Item::Agent(sent) => (words::capital(&sent.agent).into(), start(&sent.task)),
            Item::Note { text, detail, .. } => (text.clone(), detail.as_deref().map(start).unwrap_or_default()),
        },
    }
}

/// The mark at a line of the chat.
fn at(marks: &[Mark], line: f32) -> Option<usize> {
    marks.partition_point(|mark| mark.start <= line).checked_sub(1)
}

/// The first and last line in view, from the rows drawn in it.
fn in_view(marks: &[Mark], seen: &[(usize, Bounds<Pixels>)], view: Bounds<Pixels>) -> Option<(f32, f32)> {
    let line = |ix: usize, row: Bounds<Pixels>, y: Pixels| {
        let mark = marks.get(ix)?;
        let part = f32::from(y - row.top()) / f32::from(row.size.height).max(1.0);
        Some(mark.start + mark.lines * part.clamp(0.0, 1.0))
    };
    let shown = seen.iter().filter(|(_, row)| row.bottom() > view.top() && row.top() < view.bottom());
    let first = shown.clone().min_by_key(|(ix, _)| *ix)?;
    let last = shown.max_by_key(|(ix, _)| *ix)?;
    Some((line(first.0, first.1, view.top())?, line(last.0, last.1, view.bottom())?))
}

/// The bars to paint: top, height and mark. Marks that share a pixel become one bar, the one that matters most.
fn bars(marks: &[Mark], scale: Scale) -> Vec<(f32, f32, Look)> {
    let mut bars: Vec<(f32, f32, Look)> = Vec::with_capacity(marks.len().min(512));
    for mark in marks {
        let (top, bottom) = (scale.y(mark.start), scale.y(mark.start + mark.lines));
        if let Some(open) = bars.last_mut().filter(|open| bottom - open.0 < 2.0) {
            open.1 = bottom - open.0;
            if mark.look.rank() > open.2.rank() {
                open.2 = mark.look;
            }
            continue;
        }
        bars.push((top, bottom - top, mark.look));
    }
    bars
}

impl Chat {
    pub(super) fn overview(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let strip = &mut self.overview;
        strip.seen.borrow_mut().clear();
        let dt = strip.last.elapsed().as_secs_f32().min(0.05);
        strip.last = Instant::now();
        strip.lens.target = if strip.pointer.is_some() { 1.0 } else { 0.0 };
        if strip.lens.step(if Settings::get(cx).effects.motion { dt } else { 10.0 }, 16.0) {
            window.request_animation_frame();
        }
        let marks = strip.marks.clone();
        let total = marks.last().map_or(0.0, |mark| mark.start + mark.lines);
        let (pointer, middle, lens) = (strip.pointer, strip.middle, strip.lens.value);
        let card = pointer.and_then(|y| {
            let line = Scale::new(total, strip.height, middle, lens).line(y);
            let (title, text) = told(self.rows.get(at(&marks, line).filter(|_| line < total)?)?);
            let top = (y - 20.0).clamp(4.0, (strip.height - 100.0).max(4.0));
            Some(
                v_flex()
                    .absolute()
                    .right(px(WIDTH + 4.0))
                    .top(px(top))
                    .w(px(CARD))
                    .max_w_full()
                    .p_2()
                    .gap_1()
                    .border_1()
                    .border_color(p.line_strong)
                    .rounded(p.corners.normal)
                    .bg(p.raised)
                    .child(div().truncate().text_xs().font_medium().child(title))
                    .when(!text.is_empty(), |card| {
                        card.child(div().text_xs().text_color(p.muted).line_clamp(3).text_ellipsis().child(text))
                    })
                    .into_any_element(),
            )
        });
        let (seen, chat) = (strip.seen.clone(), cx.entity());
        let strip = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                let height = f32::from(bounds.size.height);
                let scale = Scale::new(total, height, middle, lens);
                let bar = |y: f32, tall: f32, wide: f32| Bounds {
                    origin: point(bounds.left() + px(4.0), bounds.top() + px(y)),
                    size: size(px((WIDTH - 8.0) * wide), px(tall)),
                };
                if let Some((from, to)) = in_view(&marks, &seen.borrow(), bounds) {
                    let (top, bottom) = (scale.y(from), scale.y(to));
                    let mut shown = bar(top, (bottom - top).max(8.0), 1.0);
                    (shown.origin.x, shown.size.width) = (bounds.left(), bounds.size.width);
                    window.paint_quad(fill(shown, p.text.opacity(if pointer.is_some() { 0.12 } else { 0.07 })));
                }
                for (ix, (top, tall, look)) in bars(&marks, scale).into_iter().enumerate() {
                    let (color, wide) = look.paint(p);
                    if look == Look::Words {
                        // Lines of text, each as long as lines of text are.
                        for line in 0..(tall / UNIT).round().max(1.0) as u32 {
                            let wide = LENGTHS[(line as usize + ix * 3) % LENGTHS.len()];
                            window.paint_quad(fill(bar(top + line as f32 * UNIT, 1.5, wide), color));
                        }
                        continue;
                    }
                    let gap = if tall >= 3.0 { 1.0 } else { 0.0 };
                    window.paint_quad(fill(bar(top, (tall - gap).max(1.0), wide), color));
                }
                window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                listen(chat, bounds, hitbox, window, cx);
            },
        );
        let strip = strip.absolute().top_0().bottom_0().right_0().w(px(WIDTH)).into_any_element();
        [Some(strip), card].into_iter().flatten().collect()
    }

    fn strip_pointed(&mut self, y: Option<f32>, height: f32, held: bool, cx: &mut Context<Self>) {
        let strip = &mut self.overview;
        if (strip.pointer, strip.height, strip.held) == (y, height, held) {
            return;
        }
        if let Some(y) = y {
            // It opens where the pointer comes in.
            let new = strip.pointer.is_none() && strip.lens.value < 0.05;
            strip.middle = if new { y } else { strip.middle.clamp(y - STILL, y + STILL) };
        }
        (strip.pointer, strip.height, strip.held) = (y, height, held);
        strip.last = Instant::now();
        if let (Some(y), true) = (y, held) {
            self.strip_go(y, cx);
        }
        cx.notify();
    }

    /// Brings the row at `y` to the top of the chat. At the end of the strip the chat follows new messages again.
    fn strip_go(&mut self, y: f32, cx: &mut Context<Self>) {
        let strip = &self.overview;
        let Some(end) = strip.marks.last().map(|mark| mark.start + mark.lines) else { return };
        let line = Scale::new(end, strip.height, strip.middle, strip.lens.value).line(y);
        let Some(ix) = at(&strip.marks, line) else { return };
        self.scroller.update(cx, |scroller, cx| {
            if line >= end - 1.0 {
                return scroller.scroll_to_end(cx);
            }
            scroller.scroll_to_offset(ListOffset { item_ix: ix, offset_in_item: px(0.) }, cx);
        });
    }
}

fn listen(chat: Entity<Chat>, bounds: Bounds<Pixels>, hitbox: gpui_kit::Hitbox, window: &mut Window, _: &mut App) {
    let height = f32::from(bounds.size.height);
    let place = move |y: Pixels| f32::from(y - bounds.top()).clamp(0.0, height);
    window.on_mouse_event({
        let (chat, hitbox) = (chat.clone(), hitbox.clone());
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase.bubble() && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                cx.stop_propagation();
                chat.update(cx, |chat, cx| chat.strip_pointed(Some(place(event.position.y)), height, true, cx));
            }
        }
    });
    window.on_mouse_event({
        let chat = chat.clone();
        move |event: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let held = chat.read(cx).overview.held && event.pressed_button == Some(MouseButton::Left);
            let y = (held || hitbox.is_hovered(window)).then(|| place(event.position.y));
            chat.update(cx, |chat, cx| chat.strip_pointed(y, height, held, cx));
        }
    });
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase.bubble() && chat.read(cx).overview.held {
            chat.update(cx, |chat, cx| chat.strip_pointed(chat.overview.pointer, height, false, cx));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(look: Look, start: f32, lines: f32) -> Mark {
        Mark { look, start, lines }
    }

    #[test]
    fn the_lens_keeps_order_and_goes_both_ways() {
        for middle in [0.0, 3.0, 250.0, 497.0, 500.0] {
            let scale = Scale::new(5000.0, 500.0, middle, 1.0);
            let mut before = -1.0;
            for line in 0..=5000 {
                let y = scale.y(line as f32);
                assert!(y > before && (0.0..=500.01).contains(&y), "line {line} at {y} with the middle at {middle}");
                assert!((scale.line(y) - line as f32).abs() < 0.5, "line {line} came back as {}", scale.line(y));
                before = y;
            }
        }
    }

    #[test]
    fn marks_grow_only_where_they_are_too_small() {
        let short = Scale::new(50.0, 500.0, 60.0, 1.0);
        assert_eq!(short.y(21.0) - short.y(20.0), UNIT);
        let long = Scale::new(5000.0, 500.0, 250.0, 1.0);
        assert!(long.y(2501.0) - long.y(2500.0) > 0.4, "a tenth of a pixel without the lens");
        assert_eq!(long.y(100.0), 10.0, "far away nothing moves");
    }

    #[test]
    fn the_mark_that_matters_most_stays() {
        let marks: Vec<Mark> = (0..1000)
            .map(|ix| mark(if ix == 500 { Look::Failed } else { Look::Step(ToolKind::Edit) }, ix as f32, 1.0))
            .collect();
        let bars = bars(&marks, Scale::new(1000.0, 200.0, 0.0, 0.0));
        assert!(bars.len() <= 120, "{}", bars.len());
        assert_eq!(bars.iter().filter(|bar| bar.2 == Look::Failed).count(), 1);
    }

    #[test]
    fn the_frame_covers_the_rows_in_view() {
        let marks = [mark(Look::Prompt, 0.0, 4.0), mark(Look::Words, 4.0, 10.0), mark(Look::Quiet, 14.0, 1.0)];
        let row = |top: f32, tall: f32| Bounds { origin: point(px(0.), px(top)), size: size(px(100.), px(tall)) };
        let view = row(0.0, 100.0);
        // Half of the prompt went out at the top, and a quarter of the answer fits.
        let seen = [(0, row(-50.0, 100.0)), (1, row(50.0, 200.0)), (2, row(250.0, 20.0))];
        assert_eq!(in_view(&marks, &seen, view), Some((2.0, 6.5)));
        assert_eq!(in_view(&marks, &[], view), None);
    }

    #[test]
    fn a_line_finds_its_mark() {
        let marks = [mark(Look::Prompt, 0.0, 4.0), mark(Look::Words, 4.0, 10.0)];
        assert_eq!(at(&marks, 0.0), Some(0));
        assert_eq!(at(&marks, 3.9), Some(0));
        assert_eq!(at(&marks, 4.0), Some(1));
        assert_eq!(at(&[], 1.0), None);
    }
}
