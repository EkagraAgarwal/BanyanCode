//! Edges to drag, for the session list, the chat and the time bar.

use std::rc::Rc;

use banyan_scene::panels::{self, Room, Span, Wanted};
use gpui_kit::component::InteractiveElementExt;
use gpui_kit::component::resizable::resize_handle;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Axis, Context, DragMoveEvent, Empty, Global, KeyDownEvent, Role, Window, div, px,
};

use crate::polish::Switch;
use crate::settings::Settings;
use crate::theme::Palette;

pub const SWITCH: Switch = Switch {
    id: "panel-edges",
    label: "Resize every panel",
    hint: "Drag the edge of the session list, the chat or the time bar. Double-click an edge to reset it.",
};

/// How far an arrow key moves an edge.
const STEP: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Sessions,
    Chat,
    Timeline,
}

/// The size under the pointer. The settings only learn the last one, because every change to them
/// rebuilds the theme.
#[derive(Default)]
struct Dragging(Option<(Edge, f32)>);

impl Global for Dragging {}

struct Ghost;

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Edge {
    const ALL: [Self; 3] = [Self::Sessions, Self::Chat, Self::Timeline];

    fn span(self) -> Span {
        match self {
            Self::Sessions => panels::SESSIONS,
            Self::Chat => panels::CHAT,
            Self::Timeline => panels::TIMELINE,
        }
    }

    fn of(self, room: Room) -> f32 {
        match self {
            Self::Sessions => room.sessions,
            Self::Chat => room.chat,
            Self::Timeline => room.timeline,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Sessions => "Resize the session list",
            Self::Chat => "Resize the chat",
            Self::Timeline => "Resize the time bar",
        }
    }

    fn save(self, size: f32, cx: &mut App) {
        Settings::change(cx, |settings| {
            *match self {
                Self::Sessions => &mut settings.sessions_width,
                Self::Chat => &mut settings.chat_width,
                Self::Timeline => &mut settings.timeline_height,
            } = size.round();
        });
    }
}

/// The size of each panel in this window. Without the switch they keep their fixed sizes.
pub fn room(window: &Window, cx: &App) -> Room {
    if !SWITCH.on(cx) {
        let usual = |shown: bool, size: f32| if shown { size } else { 0.0 };
        let settings = Settings::get(cx);
        return Room {
            sessions: usual(settings.show_sessions, panels::SESSIONS.usual),
            chat: usual(settings.show_chat, settings.chat_width),
            timeline: usual(settings.show_timeline, panels::TIMELINE.usual),
        };
    }
    fit(cx.try_global::<Dragging>().and_then(|dragging| dragging.0), window, cx)
}

fn fit(moved: Option<(Edge, f32)>, window: &Window, cx: &App) -> Room {
    let settings = Settings::get(cx);
    let wanted = |edge: Edge, shown: bool, saved: f32| {
        shown.then(|| moved.filter(|(other, _)| *other == edge).map_or(saved, |(_, size)| size))
    };
    let window = window.viewport_size();
    panels::fit(
        window.width.into(),
        window.height.into(),
        Wanted {
            sessions: wanted(Edge::Sessions, settings.show_sessions, settings.sessions_width),
            chat: wanted(Edge::Chat, settings.show_chat, settings.chat_width),
            timeline: wanted(Edge::Timeline, settings.show_timeline, settings.timeline_height),
        },
    )
}

/// The stage beside a chat of a set width, or nothing when the kit's own split should do it.
pub fn split(stage: AnyElement, chat: AnyElement, room: Room, p: Palette, cx: &App) -> Result<AnyElement, [AnyElement; 2]> {
    if !SWITCH.on(cx) {
        return Err([stage, chat]);
    }
    Ok(div()
        .size_full()
        .flex()
        .child(div().flex_1().min_w_0().h_full().child(stage))
        .child(div().w(px(room.chat)).flex_none().h_full().border_l_1().border_color(p.line_strong).child(chat))
        .into_any_element())
}

pub fn drag(event: &DragMoveEvent<Edge>, window: &mut Window, cx: &mut App) {
    let (edge, at, area) = (*event.drag(cx), event.event.position, event.bounds);
    let size = match edge {
        Edge::Sessions => at.x - area.left(),
        Edge::Chat => area.right() - at.x,
        Edge::Timeline => area.bottom() - at.y,
    };
    let shown = edge.of(fit(Some((edge, size.into())), window, cx));
    cx.set_global(Dragging(Some((edge, shown))));
    window.refresh();
}

/// The edges to grab, laid over the row of panels.
pub fn handles(room: Room, p: Palette, cx: &App) -> Vec<AnyElement> {
    if !SWITCH.on(cx) {
        return Vec::new();
    }
    Edge::ALL.into_iter().filter(|edge| edge.of(room) > 0.0).map(|edge| handle(edge, room, p)).collect()
}

fn handle(edge: Edge, room: Room, p: Palette) -> AnyElement {
    let size = edge.of(room);
    let seam = div().absolute();
    let (axis, seam) = match edge {
        Edge::Sessions => (Axis::Horizontal, seam.top_0().h_full().w(px(1.)).left(px(size - 1.0))),
        Edge::Chat => (Axis::Horizontal, seam.top_0().h_full().w(px(1.)).right(px(size - 1.0))),
        Edge::Timeline => {
            (Axis::Vertical, seam.h(px(1.)).bottom(px(size - 1.0)).left(px(room.sessions)).right(px(room.chat)))
        }
    };
    let grab = resize_handle(edge.label(), axis)
        .role(Role::Splitter)
        .aria_label(edge.label())
        .tab_index(0)
        .focus_visible(|band| band.bg(p.lime))
        .with_appearance(Rc::new(move |handle, _, _| {
            let active = handle.is_active();
            let line = div().flex_none().relative().child(
                div()
                    .absolute()
                    .map(|line| match axis {
                        Axis::Horizontal => line.top_0().h_full().left(px(-1.)).w(px(3.)),
                        Axis::Vertical => line.left_0().w_full().top(px(-1.)).h(px(3.)),
                    })
                    .group_hover("handle", |line| line.bg(p.line_strong))
                    .when(active, |line| line.bg(p.lime).group_hover("handle", |line| line.bg(p.lime))),
            );
            Some(line.size_full().into_any_element())
        }))
        .on_drag(edge, |_, _, _, cx| {
            cx.new(|cx| {
                // The drag drops its ghost however it ends, also when it is cancelled.
                cx.on_release(|_, cx| {
                    if let Some((edge, size)) = cx.default_global::<Dragging>().0.take() {
                        edge.save(size, cx);
                    }
                })
                .detach();
                Ghost
            })
        })
        .on_double_click(move |_, _, cx| edge.save(edge.span().usual, cx))
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            let grow = match (edge, event.keystroke.key.as_str()) {
                (Edge::Sessions, "right") | (Edge::Chat, "left") | (Edge::Timeline, "up") => STEP,
                (Edge::Sessions, "left") | (Edge::Chat, "right") | (Edge::Timeline, "down") => -STEP,
                (_, "home") => return edge.save(edge.span().usual, cx),
                _ => return,
            };
            cx.stop_propagation();
            let shown = edge.of(fit(Some((edge, size + grow)), window, cx));
            edge.save(shown, cx);
        });
    seam.child(grab).into_any_element()
}
