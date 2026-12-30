//! Draws the blocks a plan is made of.

use std::collections::HashSet;
use std::sync::Arc;

use banyan_client::plan::{Block, Card, Cell, Picture, Plan, Stop, Tone};
use gpui_kit::assets::IconName;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{Icon, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Hsla, Image, ImageFormat, ObjectFit, Role, SharedString, StyleRefinement,
    Window, div, img, px, relative,
};

use super::PlanView;
use crate::theme::{self, Palette};

/// The plan's drawings in the current colours. Each keeps what it was made from.
#[derive(Default)]
pub struct Pictures {
    made: Vec<(Picture, Arc<Image>)>,
    palette: Option<Palette>,
}

impl Pictures {
    /// Starts on the drawings of a plan before its page is open: the first one waits for every font of the
    /// computer to be read. Drops the drawings that are no longer in the plan.
    pub fn prepare(&mut self, plan: &Plan, p: Palette, window: &mut Window, cx: &mut App) {
        self.keep(p, cx);
        let mut wanted = Vec::new();
        for blocks in plan.sections.iter().map(|section| &section.blocks).chain([&plan.summary]) {
            find(blocks, &mut wanted);
        }
        self.made.retain(|(picture, image)| {
            let keep = wanted.contains(&picture);
            if !keep {
                image.clone().remove_asset(cx);
            }
            keep
        });
        for picture in wanted {
            self.get(picture, p).get_render_image(window, cx);
        }
    }

    /// Drops every drawing when the colours have changed.
    pub fn keep(&mut self, p: Palette, cx: &mut App) {
        if self.palette != Some(p) {
            self.made.drain(..).for_each(|(_, image)| image.remove_asset(cx));
            self.palette = Some(p);
        }
    }

    fn get(&mut self, picture: &Picture, p: Palette) -> Arc<Image> {
        if let Some((_, image)) = self.made.iter().find(|(from, _)| from == picture) {
            return image.clone();
        }
        let svg = picture.coloured(|name| theme::to_hex(colour(name, p)));
        let image = Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
        self.made.push((picture.clone(), image.clone()));
        image
    }
}

fn find<'a>(blocks: &'a [Block], into: &mut Vec<&'a Picture>) {
    for block in blocks {
        match block {
            Block::Picture(picture) => into.push(picture),
            Block::Callout(_, blocks) | Block::Details(_, blocks) => find(blocks, into),
            Block::Cards(cards) => cards.iter().for_each(|card| find(&card.blocks, into)),
            Block::Prose(_) | Block::Flow(_) | Block::Meters { .. } => {}
        }
    }
}

/// The names `plan_write` tells the agent about.
fn colour(name: &str, p: Palette) -> Hsla {
    match name {
        "muted" => p.muted,
        "line" => p.line_strong,
        "fill" => p.lifted,
        "bg" => p.bg,
        "raised" => p.raised,
        "accent" => p.sky,
        "good" => p.leaf,
        "warn" => p.amber,
        "bad" => p.coral,
        _ => p.text,
    }
}

pub fn draw(
    blocks: &[Block],
    id: &str,
    pictures: &mut Pictures,
    open: &HashSet<SharedString>,
    p: Palette,
    cx: &mut Context<PlanView>,
) -> AnyElement {
    let parts: Vec<AnyElement> = blocks
        .iter()
        .enumerate()
        .map(|(at, block)| {
            let id = SharedString::from(format!("{id}-{at}"));
            match block {
                Block::Prose(html) => prose(id, html, p),
                Block::Flow(stops) => flow(stops, p),
                Block::Cards(cards) => self::cards(cards, &id, pictures, open, p, cx),
                Block::Callout(tone, blocks) => {
                    let colour = match tone {
                        Tone::Note => p.sky,
                        Tone::Risk => p.amber,
                        Tone::Good => p.leaf,
                    };
                    let body = draw(blocks, &id, pictures, open, p, cx);
                    v_flex()
                        .px_3()
                        .py_2()
                        .gap_1()
                        .rounded(p.corners.normal)
                        .border_1()
                        .border_color(colour)
                        .child(div().text_xs().text_color(colour).child(match tone {
                            Tone::Note => "Note",
                            Tone::Risk => "Risk",
                            Tone::Good => "Good",
                        }))
                        .child(body)
                        .into_any_element()
                }
                Block::Meters { head, rows } => meters(head, rows, p),
                Block::Details(summary, blocks) => {
                    let shown = open.contains(&id);
                    let toggle = id.clone();
                    let body = shown.then(|| draw(blocks, &id, pictures, open, p, cx));
                    v_flex()
                        .rounded(p.corners.normal)
                        .border_1()
                        .border_color(p.line)
                        .child(
                            h_flex()
                                .id(ElementId::from(id.clone()))
                                .role(Role::Button)
                                .aria_label(summary.clone())
                                .aria_expanded(shown)
                                .tab_index(0)
                                .cursor_pointer()
                                .px_3()
                                .py_2()
                                .gap_2()
                                .text_sm()
                                .rounded(p.corners.normal)
                                .hover(|row| row.bg(p.lifted))
                                .focus_visible(|row| row.bg(p.lifted))
                                .child(
                                    Icon::new(if shown { IconName::ChevronDown } else { IconName::ChevronRight })
                                        .size(px(14.))
                                        .text_color(p.muted),
                                )
                                .child(summary.clone())
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle(toggle.clone(), cx))),
                        )
                        .when_some(body, |details, body| details.child(div().px_3().pb_3().pt_1().child(body)))
                        .into_any_element()
                }
                Block::Picture(picture) => {
                    let image = pictures.get(picture, p);
                    div()
                        .id(id)
                        .role(Role::Image)
                        .aria_label(picture.label.clone())
                        .w_full()
                        .max_w(px(picture.width))
                        .aspect_ratio(picture.width / picture.height)
                        .child(img(image).size_full().object_fit(ObjectFit::Contain))
                        .into_any_element()
                }
            }
        })
        .collect();
    v_flex().w_full().min_w_0().gap_3().line_height(relative(1.6)).children(parts).into_any_element()
}

fn prose(id: SharedString, html: &str, p: Palette) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .child(
            TextView::html(ElementId::from(id), SharedString::from(html.to_owned()))
                // The kit draws header cells in the hint colour, which reads as disabled.
                .style(TextViewStyle::default().table_head(StyleRefinement::default().text_color(p.text)))
                .selectable(true)
                .code_block_actions(|block, _, _| {
                    let at = block.span.map_or(0, |span| span.start);
                    Clipboard::new(("copy-code", at)).value(block.code())
                }),
        )
        .into_any_element()
}

fn flow(stops: &[Stop], p: Palette) -> AnyElement {
    let last = stops.len().saturating_sub(1);
    h_flex()
        .w_full()
        .flex_wrap()
        // A wrapping row would otherwise keep the height it has at its narrowest.
        .flex_none()
        .min_h_0()
        .items_stretch()
        .gap_y_2()
        .children(stops.iter().enumerate().map(|(at, stop)| {
            h_flex()
                .min_w_0()
                .child(
                    v_flex()
                        .h_full()
                        .max_w(px(220.))
                        .justify_center()
                        .px_3()
                        .py_2()
                        .rounded(p.corners.normal)
                        .border_1()
                        .border_color(p.line_strong)
                        .bg(p.raised)
                        .text_sm()
                        .line_height(relative(1.4))
                        .child(stop.title.clone())
                        .when(!stop.note.is_empty(), |stop_box| {
                            stop_box.child(div().text_xs().text_color(p.muted).child(stop.note.clone()))
                        }),
                )
                .when(at < last, |stop| {
                    stop.child(
                        div()
                            .px_2()
                            .flex_none()
                            .child(Icon::new(IconName::ArrowRight).size(px(14.)).text_color(p.muted)),
                    )
                })
        }))
        .into_any_element()
}

fn cards(
    cards: &[Card],
    id: &str,
    pictures: &mut Pictures,
    open: &HashSet<SharedString>,
    p: Palette,
    cx: &mut Context<PlanView>,
) -> AnyElement {
    let drawn: Vec<AnyElement> = cards
        .iter()
        .enumerate()
        .map(|(at, card)| {
            let body = draw(&card.blocks, &format!("{id}-card-{at}"), pictures, open, p, cx);
            v_flex()
                .flex_1()
                .min_w(px(180.))
                .p_3()
                .gap_1()
                .rounded(p.corners.normal)
                .border_1()
                .border_color(if card.pick { p.leaf } else { p.line })
                .bg(p.raised)
                .text_sm()
                .when(card.pick, |card| card.child(div().text_xs().text_color(p.leaf).child("Chosen")))
                .child(body)
                .into_any_element()
        })
        .collect();
    h_flex().w_full().flex_wrap().flex_none().min_h_0().items_stretch().gap_2().children(drawn).into_any_element()
}

fn meters(head: &[String], rows: &[Vec<Cell>], p: Palette) -> AnyElement {
    let columns = rows.iter().map(Vec::len).chain([head.len()]).max().unwrap_or(0);
    // A column of amounts gets the room, words beside it only what they need.
    let wide = |column: usize| rows.iter().any(|row| matches!(row.get(column), Some(Cell::Meter(_))));
    let line = |cells: Vec<AnyElement>| {
        h_flex().w_full().items_stretch().children(cells.into_iter().enumerate().map(|(column, cell)| {
            div()
                .flex_1()
                .when(wide(column), |cell| cell.flex_grow(2.0))
                .min_w_0()
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .child(cell)
        }))
    };
    let text = |text: &str| div().min_w_0().child(text.to_owned()).into_any_element();
    v_flex()
        .w_full()
        .rounded(p.corners.normal)
        .border_1()
        .border_color(p.line)
        .text_sm()
        .line_height(relative(1.4))
        .when(!head.is_empty(), |table| {
            let cells = (0..columns).map(|at| text(head.get(at).map_or("", String::as_str))).collect();
            table.child(line(cells).font_medium().bg(p.raised))
        })
        .children(rows.iter().enumerate().map(|(at, row)| {
            let cells = (0..columns)
                .map(|column| match row.get(column) {
                    Some(Cell::Text(words)) => text(words),
                    Some(Cell::Meter(share)) => div()
                        .w_full()
                        .h(px(8.))
                        .rounded(p.corners.small)
                        .bg(p.lifted)
                        .child(div().h_full().w(relative(*share)).rounded(p.corners.small).bg(p.sky))
                        .into_any_element(),
                    None => text(""),
                })
                .collect();
            line(cells).when(at > 0 || !head.is_empty(), |line| line.border_t_1().border_color(p.line))
        }))
        .into_any_element()
}

// Needs the toolkit's headless windows, which come with the driver feature.
#[cfg(all(test, feature = "driver"))]
mod tests {
    use gpui_kit::{TestAppContext, canvas, point, size};
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    #[gpui_kit::test]
    fn a_flow_that_wraps_is_only_as_high_as_its_rows(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let cx = cx.add_empty_window();
        let stop = |title: &str| Stop { title: title.into(), note: "does one thing".into() };
        let stops: Vec<Stop> = ["Berth owner", "Browser", "Server", "Session cookie"].map(stop).into();
        let p = cx.update(|_, cx| Palette::of(cx));
        let height = |width: f32, cx: &mut gpui_kit::VisualTestContext| {
            let high = Rc::new(Cell::new(0.0f32));
            let (seen, stops) = (high.clone(), stops.clone());
            cx.draw(point(px(0.), px(0.)), size(px(width), px(900.)), move |_, _| {
                let measure = canvas(move |bounds, _, _| seen.set(bounds.size.height.into()), |_, _, _, _| {});
                let section = v_flex().py_5().gap_3().child(v_flex().w_full().gap_3().child(flow(&stops, p)));
                div().w_full().child(
                    div()
                        .w_full()
                        .max_w(px(760.))
                        .mx_auto()
                        .px_6()
                        .child(div().relative().child(section).child(measure.absolute().size_full())),
                )
            });
            high.get()
        };
        let (wide, narrow) = (height(1000.0, cx), height(420.0, cx));
        let row = wide - 40.0;
        assert!((30.0..80.0).contains(&row), "one row: {row}");
        assert!(narrow - 40.0 < row * 2.0 + 20.0, "two rows: {narrow}, one: {row}");
    }
}
