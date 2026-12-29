//! A board of items in columns, arranged by dragging, with buttons or with the arrow keys.
//! The last column holds what is hidden.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FocusHandle, KeyDownEvent, Pixels, Point, Role, SharedString, Subscription,
    TestSupportExt, TextRun, Window, div, px,
};

use crate::settings::Settings;
use crate::theme::Palette;

pub struct Thing {
    /// Stored in the settings file.
    pub id: &'static str,
    pub name: &'static str,
    /// What it shows and what a click does.
    pub line: &'static str,
}

pub type Columns = Vec<Vec<String>>;

/// Drops ids this version does not know and repeats. What is in no column joins the hidden ones.
pub fn tidy(columns: Columns, things: &[Thing]) -> Columns {
    let mut seen: Vec<String> = Vec::new();
    let mut columns: Columns = columns
        .into_iter()
        .map(|column| {
            column
                .into_iter()
                .filter(|id| {
                    let fresh = things.iter().any(|thing| thing.id == id) && !seen.contains(id);
                    if fresh {
                        seen.push(id.clone());
                    }
                    fresh
                })
                .collect()
        })
        .collect();
    let missing = things.iter().map(|thing| thing.id).filter(|id| !seen.iter().any(|known| known == id));
    if let Some(hidden) = columns.last_mut() {
        hidden.extend(missing.map(str::to_owned));
    }
    columns
}

pub fn find(columns: &Columns, id: &str) -> Option<(usize, usize)> {
    columns
        .iter()
        .enumerate()
        .find_map(|(column, ids)| ids.iter().position(|known| known == id).map(|row| (column, row)))
}

/// Moves an item to a column, in front of another item or to the end.
pub fn place(columns: &mut Columns, id: &str, to: usize, before: Option<&str>) {
    if before == Some(id) || to >= columns.len() {
        return;
    }
    let Some((column, row)) = find(columns, id) else { return };
    let item = columns[column].remove(row);
    let at = before.and_then(|before| columns[to].iter().position(|known| known == before));
    let at = at.unwrap_or(columns[to].len());
    columns[to].insert(at, item);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
}

/// Moves an item one place. Says whether there was room to move.
pub fn step(columns: &mut Columns, id: &str, step: Step) -> bool {
    let Some((column, row)) = find(columns, id) else { return false };
    let (to, at) = match step {
        Step::Up if row > 0 => (column, row - 1),
        Step::Down if row + 1 < columns[column].len() => (column, row + 1),
        Step::Left if column > 0 => (column - 1, row),
        Step::Right if column + 1 < columns.len() => (column + 1, row),
        _ => return false,
    };
    let item = columns[column].remove(row);
    let at = at.min(columns[to].len());
    columns[to].insert(at, item);
    true
}

/// Which items fit in a bar, giving up the least important ones first. `keep` lists what stays
/// longest. A short item still takes room that a longer one before it could not.
pub fn fit(items: &[(&str, f32)], keep: &[&str], room: f32) -> Vec<bool> {
    let rank = |id: &str| keep.iter().position(|kept| *kept == id).unwrap_or(keep.len());
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&ix| rank(items[ix].0));
    let (mut kept, mut used) = (vec![false; items.len()], 0.);
    for ix in order {
        if used + items[ix].1 <= room {
            used += items[ix].1;
            kept[ix] = true;
        }
    }
    kept
}

/// The width of a line of text in the window's font.
pub fn measure(size: f32, window: &Window) -> impl Fn(&SharedString) -> f32 + use<> {
    let (font, system) = (window.text_style().font(), window.text_system().clone());
    move |text| {
        let run = TextRun { len: text.len(), font: font.clone(), ..Default::default() };
        f32::from(system.shape_line(text.clone(), px(size), &[run], None).width())
    }
}

struct Dragged {
    id: &'static str,
    name: &'static str,
}

/// The item under the pointer while it is dragged.
struct Ghost(&'static str, Point<Pixels>);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        div().pl(self.1.x - px(12.)).pt(self.1.y - px(12.)).child(
            div()
                .px_3()
                .py_1()
                .rounded(p.corners.normal)
                .border_1()
                .border_color(p.lime)
                .bg(p.raised)
                .text_color(p.text)
                .text_sm()
                .child(self.0),
        )
    }
}

pub struct Board {
    titles: &'static [&'static str],
    things: &'static [Thing],
    read: fn(&Settings) -> Columns,
    write: fn(&mut Settings, Columns),
    picked: Option<&'static str>,
    /// One per item, so an item keeps the keyboard when it changes column.
    focus: Vec<FocusHandle>,
    _settings: Subscription,
}

impl Board {
    pub fn new(
        titles: &'static [&'static str],
        things: &'static [Thing],
        read: fn(&Settings) -> Columns,
        write: fn(&mut Settings, Columns),
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = things.iter().map(|_| cx.focus_handle().tab_stop(true)).collect();
        let settings = cx.observe_global::<Settings>(|_, cx| cx.notify());
        Self { titles, things, read, write, picked: None, focus, _settings: settings }
    }

    fn columns(&self, cx: &App) -> Columns {
        tidy((self.read)(Settings::get(cx)), self.things)
    }

    fn save(&self, columns: Columns, cx: &mut Context<Self>) {
        let write = self.write;
        Settings::change(cx, |s| write(s, columns));
    }

    fn drop_on(&mut self, dragged: &'static str, to: usize, before: Option<&str>, cx: &mut Context<Self>) {
        self.picked = Some(dragged);
        let mut columns = self.columns(cx);
        place(&mut columns, dragged, to, before);
        self.save(columns, cx);
        cx.notify();
    }

    fn step(&mut self, id: &'static str, to: Step, cx: &mut Context<Self>) {
        self.picked = Some(id);
        let mut columns = self.columns(cx);
        if step(&mut columns, id, to) {
            self.save(columns, cx);
        }
        cx.notify();
    }

    fn card(&self, thing: &'static Thing, column: usize, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let focus = self.focus.get(self.things.iter().position(|known| known.id == thing.id)?)?;
        let hidden = column + 1 == self.titles.len();
        let picked = self.picked == Some(thing.id);
        let card = h_flex()
            .id(SharedString::from(format!("arrange-{}", thing.id)))
            .test_support()
            .role(Role::Button)
            .aria_label(thing.name)
            .track_focus(focus)
            .h(px(28.))
            .flex_none()
            .pl_1()
            .pr_2()
            .gap_1()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(if picked { p.lime } else { p.line })
            .bg(if picked { p.lifted } else { p.raised })
            .text_sm()
            .text_color(if hidden { p.muted } else { p.text })
            .cursor_grab()
            .hover(|card| card.bg(p.lifted))
            .focus_visible(|card| card.border_color(p.lime))
            .child(Icon::new(IconName::EllipsisVertical).xsmall().text_color(p.faint))
            .child(div().flex_1().min_w_0().truncate().child(thing.name))
            .tooltip(|window, cx| Tooltip::new(thing.line).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picked = Some(thing.id);
                cx.notify();
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let to = match event.keystroke.key.as_str() {
                    "up" => Step::Up,
                    "down" => Step::Down,
                    "left" => Step::Left,
                    "right" => Step::Right,
                    _ => return,
                };
                cx.stop_propagation();
                this.step(thing.id, to, cx);
            }))
            .on_drag(Dragged { id: thing.id, name: thing.name }, |dragged, at, _, cx| {
                cx.stop_propagation();
                cx.new(|_| Ghost(dragged.name, at))
            })
            .drag_over::<Dragged>(move |card, _, _, _| card.border_color(p.lime))
            .on_drop(
                cx.listener(move |this, dragged: &Dragged, _, cx| this.drop_on(dragged.id, column, Some(thing.id), cx)),
            );
        Some(card.into_any_element())
    }

    fn column(&self, ix: usize, ids: &[String], p: Palette, cx: &mut Context<Self>) -> Div {
        let cards: Vec<AnyElement> = ids
            .iter()
            .filter_map(|id| self.things.iter().find(|thing| thing.id == id))
            .filter_map(|thing| self.card(thing, ix, p, cx))
            .collect();
        let empty = cards.is_empty();
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .text_sm()
                    .child(self.titles[ix])
                    .child(div().text_xs().text_color(p.faint).child(cards.len().to_string())),
            )
            .child(
                v_flex()
                    .id(("arrange-column", ix))
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .p_1()
                    .gap_1()
                    .rounded(p.corners.large)
                    .border_1()
                    .border_color(p.line)
                    .bg(p.bg)
                    .overflow_y_scroll()
                    .drag_over::<Dragged>(move |column, _, _, _| column.border_color(p.line_strong).bg(p.raised))
                    .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                        this.drop_on(dragged.id, ix, None, cx);
                    }))
                    .children(cards)
                    .when(empty, |column| {
                        column.child(div().p_2().text_center().text_sm().text_color(p.faint).child("Drop items here"))
                    }),
            )
    }

    /// Says what the picked item is, with buttons that do what dragging does.
    fn tools(&self, columns: &Columns, p: Palette, cx: &mut Context<Self>) -> Div {
        let row = h_flex().h(px(30.)).flex_none().gap_2().text_sm();
        let picked = self.picked.and_then(|id| self.things.iter().find(|thing| thing.id == id));
        let Some(thing) = picked else {
            return row.text_color(p.muted).child("Drag an item to move it, or pick one and use the arrow keys.");
        };
        let (column, at) = find(columns, thing.id).unwrap_or_default();
        let last = columns.len().saturating_sub(1);
        let button = |id: &'static str, icon: IconName, tip: String, to: Step, able: bool| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .tooltip(tip)
                .disabled(!able)
                .on_click(cx.listener(move |this, _, _, cx| this.step(thing.id, to, cx)))
        };
        let beside = |ix: Option<usize>| {
            ix.and_then(|ix| self.titles.get(ix)).map_or("Move".to_owned(), |title| format!("Move to {title}"))
        };
        row.child(div().flex_none().child(thing.name))
            .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(thing.line))
            .child(button("arrange-up", IconName::ArrowUp, "Move up".into(), Step::Up, at > 0))
            .child(button(
                "arrange-down",
                IconName::ArrowDown,
                "Move down".into(),
                Step::Down,
                columns.get(column).is_some_and(|ids| at + 1 < ids.len()),
            ))
            .child(button("arrange-left", IconName::ArrowLeft, beside(column.checked_sub(1)), Step::Left, column > 0))
            .child(button("arrange-right", IconName::ArrowRight, beside(Some(column + 1)), Step::Right, column < last))
            .child(
                Button::new("arrange-hide")
                    .ghost()
                    .small()
                    .icon(IconName::EyeOff)
                    .tooltip("Hide")
                    .disabled(column == last)
                    .on_click(cx.listener(move |this, _, _, cx| this.drop_on(thing.id, last, None, cx))),
            )
    }
}

impl Render for Board {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let columns = self.columns(cx);
        let drawn: Vec<Div> = columns.iter().enumerate().map(|(ix, ids)| self.column(ix, ids, p, cx)).collect();
        v_flex()
            .size_full()
            .gap_2()
            .child(h_flex().flex_1().min_h_0().items_stretch().gap_3().children(drawn))
            .child(self.tools(&columns, p, cx))
    }
}

/// Opens a feature's own screen, in place of any other one.
pub fn open_screen<V: Render>(title: &'static str, tall: f32, view: Entity<V>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).clamp(px(300.), px(tall));
        dialog
            .title(title)
            .w((size.width - px(48.)).min(px(900.)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const THINGS: &[Thing] = &[
        Thing { id: "a", name: "A", line: "" },
        Thing { id: "b", name: "B", line: "" },
        Thing { id: "c", name: "C", line: "" },
        Thing { id: "d", name: "D", line: "" },
    ];

    fn columns(text: &str) -> Columns {
        text.split('|').map(|column| column.chars().map(String::from).collect()).collect()
    }

    #[test]
    fn unknown_and_repeated_items_go_and_new_ones_start_hidden() {
        assert_eq!(tidy(columns("axa|b|"), THINGS), columns("a|b|cd"));
        assert_eq!(tidy(columns("|a|a"), THINGS), columns("|a|bcd"));
        assert!(tidy(Vec::new(), THINGS).is_empty());
    }

    #[test]
    fn dropping_puts_an_item_before_another_or_last() {
        let mut board = columns("ab|c|d");
        place(&mut board, "d", 0, Some("b"));
        assert_eq!(board, columns("adb|c|"));
        place(&mut board, "a", 0, Some("a"));
        assert_eq!(board, columns("adb|c|"));
        place(&mut board, "a", 0, Some("b"));
        assert_eq!(board, columns("dab|c|"));
        place(&mut board, "d", 1, None);
        assert_eq!(board, columns("ab|cd|"));
        place(&mut board, "d", 9, None);
        place(&mut board, "nope", 0, None);
        assert_eq!(board, columns("ab|cd|"));
    }

    #[test]
    fn steps_stop_at_the_edges() {
        let mut board = columns("ab||cd");
        assert!(!step(&mut board, "a", Step::Up));
        assert!(!step(&mut board, "a", Step::Left));
        assert!(step(&mut board, "a", Step::Down));
        assert_eq!(board, columns("ba||cd"));
        assert!(step(&mut board, "a", Step::Right));
        assert!(step(&mut board, "a", Step::Right));
        assert_eq!(board, columns("b||acd"));
        assert!(!step(&mut board, "a", Step::Right));
        assert!(!step(&mut board, "nope", Step::Up));
    }

    #[test]
    fn a_narrow_bar_gives_up_the_least_important_first() {
        let keep = ["waiting", "cost", "clock"];
        let fit = |items: &[(&str, f32)], room| fit(items, &keep, room);
        let items = [("title", 200.), ("cost", 40.), ("waiting", 100.), ("clock", 35.)];
        assert_eq!(fit(&items, 400.), [true, true, true, true]);
        assert_eq!(fit(&items, 300.), [false, true, true, true]);
        assert_eq!(fit(&items, 150.), [false, true, true, false]);
        assert_eq!(fit(&items, 60.), [false, true, false, false]);
        assert_eq!(fit(&items, 0.), [false; 4]);
    }
}
