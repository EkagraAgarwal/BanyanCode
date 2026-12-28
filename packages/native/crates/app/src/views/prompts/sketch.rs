//! Layout sketch: boxes on a grid that become a drawing and a description an agent can follow.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use banyan_client::prompts::sketch as text;
use banyan_client::prompts::{Size, keep, load};
use banyan_scene::math::{V2, v2};
use banyan_scene::sketch::{CELL_RATIO, Corner, Grip, History, Kind, Rect, Sketch, fit, starts};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{Disableable, IndexPath, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, FocusHandle, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Subscription, Task, TextAlign, Window,
    canvas, div, fill, outline, point, px, size,
};

use super::{Desk, DeskEvent, Group, kit};
use crate::paint::Shapes;
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "sketch",
    name: "Layout sketch",
    about: "Draw a rough screen with boxes and put it in the prompt as a drawing and in words.",
    group: Group::Write,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| SketchView::new(desk, window, cx)).into()
    },
});

const SAVE_AFTER: Duration = Duration::from_millis(400);
/// The canvas is never higher than this, so the preview stays in reach.
const HIGHEST: f32 = 330.;
/// How near a corner the pointer has to be, in pixels.
const REACH: f32 = 8.;
const WIDE: (i32, i32) = (64, 20);
const TALL: (i32, i32) = (32, 28);

enum Drag {
    Draw { from: V2, to: V2 },
    Move { ix: usize, from: V2, before: Sketch },
    Stretch { ix: usize, corner: Corner, before: Sketch },
}

struct SketchView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    name: Entity<InputState>,
    kinds: Entity<SelectState<Vec<SharedString>>>,
    sketch: Sketch,
    history: History,
    /// The box being renamed, so a name is one step to undo and not one per letter.
    naming: Option<usize>,
    selected: Option<usize>,
    /// What the next box will be.
    kind: Kind,
    drag: Option<Drag>,
    grip: Grip,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The width there is for the canvas.
    room: f32,
    with_drawing: bool,
    with_words: bool,
    drawing: SharedString,
    words: SharedString,
    /// What went into the draft last.
    added: String,
    drafted: bool,
    path: PathBuf,
    ready: bool,
    unsaved: bool,
    saving: Option<Task<()>>,
    note: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

fn title(kind: Kind) -> &'static str {
    match kind {
        Kind::Area => "Area",
        Kind::Text => "Text",
        Kind::Button => "Button",
        Kind::Input => "Input",
        Kind::List => "List",
        Kind::Picture => "Picture",
    }
}

impl SketchView {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name this box"));
        let kinds = Kind::ALL.map(|kind| SharedString::from(title(kind))).to_vec();
        let kinds = cx.new(|cx| SelectState::new(kinds, Some(IndexPath::default()), window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.named(window, cx),
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                InputEvent::Blur => this.naming = None,
                InputEvent::Focus => {}
            }),
            cx.subscribe_in(&kinds, window, |this, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(Some(picked)) = event else { return };
                let kind = Kind::ALL.into_iter().find(|kind| title(*kind) == picked.as_ref());
                if let (Some(ix), Some(kind)) = (this.selected, kind) {
                    this.change(window, cx, |sketch| sketch.turn_into(ix, kind));
                }
            }),
            cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
                DeskEvent::Draft => this.look_at_draft(cx),
                DeskEvent::Session => this.follow(window, cx),
                DeskEvent::Handed(_) => {}
            }),
            cx.on_app_quit(|this, _| {
                this.write_now();
                async {}
            }),
        ];
        let mut this = Self {
            path: Self::file(&desk, cx),
            desk,
            focus: cx.focus_handle(),
            name,
            kinds,
            sketch: Sketch::default(),
            history: History::default(),
            naming: None,
            selected: None,
            kind: Kind::Area,
            drag: None,
            grip: Grip::Paper,
            bounds: Rc::default(),
            room: 0.,
            with_drawing: true,
            with_words: true,
            drawing: SharedString::default(),
            words: SharedString::default(),
            added: String::new(),
            drafted: false,
            ready: false,
            unsaved: false,
            saving: None,
            note: None,
            _subscriptions: subscriptions,
        };
        this.open(window, cx);
        this
    }

    fn file(desk: &Entity<Desk>, cx: &App) -> PathBuf {
        let desk = desk.read(cx);
        let state = desk.state.read(cx);
        let key = state.shown().map_or_else(|| format!("new in {}", state.directory), ToString::to_string);
        text::file(&desk.folders(cx), &key)
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = Self::file(&self.desk, cx);
        if path != self.path {
            self.write_now();
            self.path = path;
            self.open(window, cx);
        }
    }

    /// Reads the sketch of this session.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ready = false;
        self.unsaved = false;
        (self.sketch, self.history, self.note, self.drag) = (Sketch::default(), History::default(), None, None);
        self.added.clear();
        self.select(None, window, cx);
        self.redraw(cx);
        let path = self.path.clone();
        let read = cx.background_executor().spawn(async move { load(&path) });
        let path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let found = read.await;
            this.update_in(cx, |this, _, cx| {
                if this.path != path {
                    return;
                }
                this.ready = true;
                match found {
                    Ok(Some(kept)) if this.sketch.shapes.is_empty() => this.sketch = Sketch::read(&kept),
                    Ok(_) => {}
                    Err(error) => this.note = Some(format!("The last sketch could not be read: {error}").into()),
                }
                this.redraw(cx);
            })
            .ok();
        })
        .detach();
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        self.unsaved = true;
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Ok((path, kept)) = this.update(cx, |this, _| (this.path.clone(), this.kept())) else { return };
            let file = path.clone();
            let result = cx.background_executor().spawn(async move { keep(&file, &kept) }).await;
            this.update(cx, |this, cx| {
                if this.path != path {
                    return;
                }
                this.unsaved = result.is_err();
                let note = result.err().map(|error| format!("The sketch was not saved: {error}").into());
                if this.note != note {
                    this.note = note;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn kept(&self) -> String {
        if self.sketch.shapes.is_empty() { String::new() } else { self.sketch.write() }
    }

    fn write_now(&mut self) {
        self.saving = None;
        if std::mem::take(&mut self.unsaved)
            && let Err(error) = keep(&self.path, &self.kept())
        {
            tracing::warn!(%error, "the sketch was not saved");
        }
    }

    /// Both forms of the sketch, made again only when it changed.
    fn redraw(&mut self, cx: &mut Context<Self>) {
        self.drawing = self.sketch.drawing().into();
        self.words = self.sketch.description().into();
        self.look_at_draft(cx);
        cx.notify();
    }

    fn passage(&self) -> String {
        if self.sketch.shapes.is_empty() {
            return String::new();
        }
        text::passage(self.with_drawing.then_some(&*self.drawing), self.with_words.then_some(&*self.words))
    }

    fn look_at_draft(&mut self, cx: &mut Context<Self>) {
        let drafted = !self.added.is_empty() && self.desk.read(cx).text(cx).contains(&self.added);
        if self.drafted != drafted {
            self.drafted = drafted;
            cx.notify();
        }
    }

    /// Makes one change that can be undone.
    fn change(&mut self, window: &mut Window, cx: &mut Context<Self>, make: impl FnOnce(&mut Sketch)) {
        let before = self.sketch.clone();
        make(&mut self.sketch);
        self.naming = None;
        self.settle(before, window, cx);
    }

    /// Records a change that was already made.
    fn settle(&mut self, before: Sketch, window: &mut Window, cx: &mut Context<Self>) {
        if before != self.sketch {
            self.history.record(before);
            self.save_soon(cx);
        }
        self.select(self.selected, window, cx);
        self.redraw(cx);
    }

    fn select(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = ix.filter(|&ix| ix < self.sketch.shapes.len());
        let shape = self.selected.map(|ix| &self.sketch.shapes[ix]);
        let name = shape.map(|shape| shape.name.clone()).unwrap_or_default();
        if self.name.read(cx).value() != name {
            self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        }
        let row = shape.and_then(|shape| Kind::ALL.iter().position(|&kind| kind == shape.kind)).unwrap_or(0);
        self.kinds
            .update(cx, |kinds, cx| kinds.set_selected_index(Some(IndexPath::default().row(row)), window, cx));
        cx.notify();
    }

    fn named(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.selected else { return };
        let name = self.name.read(cx).value();
        let before = self.sketch.clone();
        self.sketch.rename(ix, &name);
        if before == self.sketch {
            return;
        }
        if self.naming != Some(ix) {
            self.history.record(before);
            self.naming = Some(ix);
        }
        self.save_soon(cx);
        self.redraw(cx);
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let moved =
            if back { self.history.undo(&mut self.sketch) } else { self.history.redo(&mut self.sketch) };
        if !moved {
            return;
        }
        self.naming = None;
        self.select(self.selected, window, cx);
        self.save_soon(cx);
        self.redraw(cx);
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.selected.take() {
            self.change(window, cx, |sketch| sketch.remove(ix));
        }
    }

    fn use_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passage = self.passage();
        if passage.is_empty() {
            return;
        }
        let draft = self.desk.read(cx).text(cx);
        let newer = self.drafted.then(|| text::replaced(&draft, &self.added, &passage)).flatten();
        self.desk.update(cx, |desk, cx| match newer {
            Some(draft) => desk.set_text(draft, window, cx),
            None => desk.add(&passage, window, cx),
        });
        self.added = passage;
        self.look_at_draft(cx);
        cx.notify();
    }

    fn cell(&self) -> f32 {
        let (cols, rows) = (self.sketch.cols as f32, self.sketch.rows as f32);
        (self.room / cols).min(HIGHEST / (rows * CELL_RATIO)).max(1.)
    }

    fn at(&self, position: Point<Pixels>) -> V2 {
        let (origin, cell) = (self.bounds.get().origin, self.cell());
        v2(f32::from(position.x - origin.x) / cell, f32::from(position.y - origin.y) / (cell * CELL_RATIO))
    }

    fn grip_at(&self, position: Point<Pixels>) -> Grip {
        let cell = self.cell();
        self.sketch.grip(self.at(position), self.selected, v2(REACH / cell, REACH / (cell * CELL_RATIO)))
    }

    fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.naming = None;
        let at = self.at(event.position);
        match self.grip_at(event.position) {
            Grip::Corner(ix, corner) => self.drag = Some(Drag::Stretch { ix, corner, before: self.sketch.clone() }),
            Grip::Box(ix) => {
                self.select(Some(ix), window, cx);
                if event.click_count >= 2 {
                    self.name.update(cx, |name, cx| name.focus(window, cx));
                    return;
                }
                self.drag = Some(Drag::Move { ix, from: at, before: self.sketch.clone() });
            }
            Grip::Paper => self.drag = Some(Drag::Draw { from: at, to: at }),
        }
        cx.notify();
    }

    fn dragged(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let at = self.at(position);
        match &mut self.drag {
            None => return,
            Some(Drag::Draw { to, .. }) => *to = at,
            Some(Drag::Move { ix, from, before }) => {
                let (dx, dy) = ((at.x - from.x).round() as i32, (at.y - from.y).round() as i32);
                let mut next = before.clone();
                next.shift(*ix, dx, dy);
                if next == self.sketch {
                    return;
                }
                self.sketch = next;
            }
            Some(Drag::Stretch { ix, corner, before }) => {
                let mut next = before.clone();
                next.stretch(*ix, *corner, at);
                if next == self.sketch {
                    return;
                }
                self.sketch = next;
            }
        }
        cx.notify();
    }

    fn released(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            None => {}
            Some(Drag::Draw { from, to }) => match self.sketch.drawn(from, to, self.kind) {
                Some(at) => {
                    let kind = self.kind;
                    let mut added = None;
                    self.change(window, cx, |sketch| added = sketch.add(at, kind, ""));
                    self.select(added, window, cx);
                }
                None => self.select(self.sketch.hit(from), window, cx),
            },
            Some(Drag::Move { before, .. } | Drag::Stretch { before, .. }) => self.settle(before, window, cx),
        }
        cx.notify();
    }

    fn hovered(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let grip = self.grip_at(event.position);
        if self.drag.is_none() && grip != self.grip {
            self.grip = grip;
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        let main = keys.modifiers.control || keys.modifiers.platform;
        match (keys.key.as_str(), self.selected) {
            ("z", _) if main => self.step(!keys.modifiers.shift, window, cx),
            ("y", _) if main => self.step(false, window, cx),
            ("escape", _) if self.drag.is_some() => {
                if let Some(Drag::Move { before, .. } | Drag::Stretch { before, .. }) = self.drag.take() {
                    self.sketch = before;
                }
                self.redraw(cx);
            }
            ("escape", Some(_)) => self.select(None, window, cx),
            ("delete" | "backspace", Some(_)) => self.remove(window, cx),
            ("enter", Some(_)) => self.name.update(cx, |name, cx| name.focus(window, cx)),
            (key @ ("left" | "right" | "up" | "down"), Some(ix)) => {
                let (dx, dy) = match key {
                    "left" => (-1, 0),
                    "right" => (1, 0),
                    "up" => (0, -1),
                    _ => (0, 1),
                };
                let grow = keys.modifiers.shift;
                self.change(window, cx, |sketch| {
                    if !grow {
                        return sketch.shift(ix, dx, dy);
                    }
                    let end = sketch.shapes[ix].at.corner(Corner::BottomRight);
                    sketch.stretch(ix, Corner::BottomRight, v2(end.x + dx as f32, end.y + dy as f32));
                });
            }
            (_, Some(_)) if !main && !keys.modifiers.alt => {
                let typed = keys.key_char.clone().filter(|typed| !typed.chars().any(char::is_control));
                let Some(typed) = typed.filter(|typed| !typed.trim().is_empty()) else { return };
                self.name.update(cx, |name, cx| {
                    name.set_value(typed, window, cx);
                    name.focus(window, cx);
                });
                self.named(window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn canvas(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let cell = self.cell();
        let (wide, high) = (cell * self.sketch.cols as f32, cell * CELL_RATIO * self.sketch.rows as f32);
        let picture = Picture {
            order: self.sketch.order(),
            labels: (0..self.sketch.shapes.len()).map(|ix| self.sketch.label(ix)).collect(),
            sketch: self.sketch.clone(),
            selected: self.selected,
            drawn: match &self.drag {
                Some(Drag::Draw { from, to }) => self.sketch.drawn(*from, *to, self.kind),
                _ => None,
            },
            cell,
        };
        let (known, this, dragging) = (self.bounds.clone(), cx.entity(), self.drag.is_some());
        let paint = canvas(
            move |bounds, _, _| known.set(bounds),
            move |bounds, (), window, cx| {
                picture.paint(bounds, p, window, cx);
                if !dragging {
                    return;
                }
                // A drag goes on when the pointer leaves the canvas.
                let view = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.bubble() {
                        view.update(cx, |this, cx| this.dragged(event.position, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase.bubble() {
                        this.update(cx, |this, cx| this.released(window, cx));
                    }
                });
            },
        )
        .size_full();
        let cursor = match (&self.drag, self.grip) {
            (Some(Drag::Move { .. }), _) => CursorStyle::ClosedHand,
            (Some(Drag::Draw { .. }), _) => CursorStyle::Crosshair,
            (_, Grip::Corner(_, Corner::TopLeft | Corner::BottomRight)) => CursorStyle::ResizeUpLeftDownRight,
            (_, Grip::Corner(..)) => CursorStyle::ResizeUpRightDownLeft,
            (_, Grip::Box(_)) => CursorStyle::OpenHand,
            _ => CursorStyle::Crosshair,
        };
        let empty = self.sketch.shapes.is_empty() && self.drag.is_none() && self.ready;
        div()
            .id("sketch-canvas")
            .relative()
            .flex_none()
            .w(px(wide))
            .h(px(high))
            .track_focus(&self.focus)
            .tab_index(0)
            .cursor(cursor)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_mouse_move(cx.listener(Self::hovered))
            .child(paint)
            .when(empty, |page| page.child(self.welcome(p, cx)))
            .into_any_element()
    }

    /// What to do with an empty page.
    fn welcome(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let layouts = starts().into_iter().enumerate().map(|(ix, (name, _))| {
            Button::new(("sketch-start", ix)).xsmall().label(name).on_click(cx.listener(move |this, _, window, cx| {
                if let Some((_, start)) = starts().into_iter().nth(ix) {
                    this.change(window, cx, |sketch| *sketch = start);
                }
            }))
        });
        div().absolute().size_full().flex().items_center().justify_center().child(
            v_flex()
                .max_w_full()
                .items_center()
                .gap_2()
                .p_2()
                .child(
                    div()
                        .text_sm()
                        .text_center()
                        .text_color(p.muted)
                        .child("Drag on the page to draw a box, or start from a layout."),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .justify_center()
                        .gap_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(layouts),
                ),
        )
    }

    fn tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let kinds = Kind::ALL.into_iter().enumerate().map(|(ix, kind)| {
            Button::new(("sketch-kind", ix))
                .ghost()
                .xsmall()
                .label(title(kind))
                .selected(self.kind == kind)
                .tooltip(format!("The next box you draw is this: {}", kind.word()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind = kind;
                    cx.notify();
                }))
        });
        let tall = self.sketch.rows as f32 * CELL_RATIO > self.sketch.cols as f32;
        let page = if tall { WIDE } else { TALL };
        kit::bar()
            .gap_1()
            .children(kinds)
            .child(div().flex_1())
            .child(
                Button::new("sketch-undo")
                    .ghost()
                    .xsmall()
                    .label("Undo")
                    .disabled(!self.history.can_undo())
                    .tooltip("Take back the last change (Ctrl+Z)")
                    .on_click(cx.listener(|this, _, window, cx| this.step(true, window, cx))),
            )
            .child(
                Button::new("sketch-redo")
                    .ghost()
                    .xsmall()
                    .label("Redo")
                    .disabled(!self.history.can_redo())
                    .tooltip("Make the change again (Ctrl+Shift+Z)")
                    .on_click(cx.listener(|this, _, window, cx| this.step(false, window, cx))),
            )
            .child(
                Button::new("sketch-page")
                    .ghost()
                    .xsmall()
                    .label(if tall { "Wide screen" } else { "Phone screen" })
                    .tooltip("Change the shape of the page. The boxes stay on it.")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change(window, cx, |sketch| sketch.turn_page(page.0, page.1));
                    })),
            )
            .child(
                Button::new("sketch-clear")
                    .ghost()
                    .xsmall()
                    .label("Clear")
                    .disabled(self.sketch.shapes.is_empty())
                    .tooltip("Remove every box. Undo brings them back.")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.selected = None;
                        this.change(window, cx, |sketch| sketch.shapes.clear());
                    })),
            )
    }

    /// The selected box, or how to work with boxes.
    fn inspector(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(shape) = self.selected.and_then(|ix| self.sketch.shapes.get(ix)) else {
            let hint = "Click a box to select it. Drag an area by its edge, and anything else by any part.";
            return h_flex().flex_none().min_h(px(24.)).child(kit::small(hint, p)).into_any_element();
        };
        h_flex()
            .flex_none()
            .flex_wrap()
            .min_h(px(24.))
            .gap_2()
            .child(div().w(px(200.)).child(Input::new(&self.name).xsmall().aria_label("Name of the box")))
            .child(
                div().w(px(96.)).child(Select::new(&self.kinds).xsmall().accessibility_label("What the box is")),
            )
            .child(kit::small(format!("{} by {}", shape.at.w, shape.at.h), p))
            .child(
                Button::new("sketch-remove")
                    .ghost()
                    .xsmall()
                    .label("Remove")
                    .tooltip("Remove this box and keep what is in it (Delete)")
                    .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))),
            )
            .into_any_element()
    }

    fn preview(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let passage = self.passage();
        let same = self.drafted && self.added == passage;
        let label = match (same, self.drafted) {
            (true, _) => "In the draft",
            (false, true) => "Update the draft",
            (false, false) => "Use this",
        };
        let size = if passage.is_empty() { String::new() } else { Size::of(&passage).label() };
        let nothing = !self.sketch.shapes.is_empty() && passage.is_empty();
        v_flex()
            .min_w_0()
            .gap_2()
            .child(
                kit::bar()
                    .gap_3()
                    .child(Checkbox::new("sketch-drawing").label("Drawing").checked(self.with_drawing).on_change(
                        cx.listener(|this, &on: &bool, _, cx| {
                            this.with_drawing = on;
                            cx.notify();
                        }),
                    ))
                    .child(Checkbox::new("sketch-words").label("In words").checked(self.with_words).on_change(
                        cx.listener(|this, &on: &bool, _, cx| {
                            this.with_words = on;
                            cx.notify();
                        }),
                    ))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(size))
                    .child(
                        Button::new("sketch-use")
                            .primary()
                            .small()
                            .label(label)
                            .disabled(passage.is_empty() || same)
                            .tooltip("Put the ticked forms at the end of the draft")
                            .on_click(cx.listener(|this, _, window, cx| this.use_it(window, cx))),
                    ),
            )
            .when(nothing, |preview| {
                preview.child(kit::hint("Tick the drawing, the words or both to put the sketch in the draft.", p))
            })
            .when(!self.sketch.shapes.is_empty() && self.with_drawing, |preview| {
                let lines = self.drawing.lines().map(|line| div().h(px(16.)).child(line.to_owned()));
                preview.child(
                    kit::quote("", p, cx).id("sketch-drawing-text").overflow_x_scroll().child(
                        div().whitespace_nowrap().text_size(px(12.)).line_height(px(16.)).children(lines),
                    ),
                )
            })
            .when(!self.sketch.shapes.is_empty() && self.with_words, |preview| {
                let lines = self.words.lines().map(|line| {
                    let inner = line.trim_start();
                    div().pl(px((line.len() - inner.len()) as f32 * 7.)).child(inner.to_owned())
                });
                preview.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .p_2()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.line)
                        .bg(p.bg)
                        .text_sm()
                        .children(lines),
                )
            })
    }
}

/// One frame of the canvas, taken out of the view so painting borrows nothing.
struct Picture {
    sketch: Sketch,
    order: Vec<usize>,
    labels: Vec<String>,
    selected: Option<usize>,
    drawn: Option<Rect>,
    cell: f32,
}

impl Picture {
    fn place(&self, at: Rect, page: Bounds<Pixels>) -> Bounds<Pixels> {
        let (across, down) = (self.cell, self.cell * CELL_RATIO);
        Bounds::new(
            point(page.origin.x + px(at.x as f32 * across), page.origin.y + px(at.y as f32 * down)),
            size(px(at.w as f32 * across), px(at.h as f32 * down)),
        )
    }

    fn paint(&self, page: Bounds<Pixels>, p: Palette, window: &mut Window, cx: &mut App) {
        window.paint_quad(fill(page, p.bg));
        for x in (4..self.sketch.cols).step_by(4) {
            let line = Bounds::new(
                point(page.origin.x + px(x as f32 * self.cell), page.origin.y),
                size(px(1.), page.size.height),
            );
            window.paint_quad(fill(line, p.raised));
        }
        for y in (2..self.sketch.rows).step_by(2) {
            let line = Bounds::new(
                point(page.origin.x, page.origin.y + px(y as f32 * self.cell * CELL_RATIO)),
                size(page.size.width, px(1.)),
            );
            window.paint_quad(fill(line, p.raised));
        }
        window.paint_quad(outline(page, p.line_strong, Default::default()));
        for &ix in &self.order {
            self.shape(ix, page, p, window, cx);
        }
        if let Some(at) = self.drawn {
            window.paint_quad(outline(self.place(at, page), p.lime, Default::default()).border_widths(px(2.)));
        }
        let Some(shape) = self.selected.and_then(|ix| self.sketch.shapes.get(ix)) else { return };
        let bounds = self.place(shape.at, page);
        window.paint_quad(outline(bounds, p.lime, Default::default()).border_widths(px(2.)));
        for corner in Corner::ALL {
            let at = shape.at.corner(corner);
            let middle = point(
                page.origin.x + px(at.x * self.cell - 3.5),
                page.origin.y + px(at.y * self.cell * CELL_RATIO - 3.5),
            );
            window.paint_quad(fill(Bounds::new(middle, size(px(7.), px(7.))), p.lime));
        }
    }

    fn shape(&self, ix: usize, page: Bounds<Pixels>, p: Palette, window: &mut Window, cx: &mut App) {
        let shape = &self.sketch.shapes[ix];
        let whole = self.place(shape.at, page);
        // A gap between neighbours, so two boxes never look like one.
        let bounds = Bounds::new(
            whole.origin + point(px(1.), px(1.)),
            size(whole.size.width - px(2.), whole.size.height - px(2.)),
        );
        let label = &self.labels[ix];
        let line = self.cell * CELL_RATIO;
        let first = Bounds::new(bounds.origin, size(bounds.size.width, px(line - 2.)));
        let (back, border) = match shape.kind {
            Kind::Area => (p.raised, p.line_strong),
            Kind::Text => (p.lifted, p.lifted),
            Kind::Button => (p.lifted, p.muted),
            Kind::Input | Kind::List | Kind::Picture => (p.bg, p.line_strong),
        };
        window.paint_quad(fill(bounds, back).corner_radii(px(3.)));
        if shape.kind != Kind::Text {
            window.paint_quad(outline(bounds, border, Default::default()).corner_radii(px(3.)));
        }
        match shape.kind {
            Kind::Button => self.write(label, bounds, TextAlign::Center, p.text, p, window, cx),
            Kind::Picture => {
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let mut cross = Shapes::new(bounds.origin, p);
                cross.line(v2(1., 1.), v2(w - 1., h - 1.), 1., p.line);
                cross.line(v2(1., h - 1.), v2(w - 1., 1.), 1., p.line);
                cross.paint(window);
                self.write(label, bounds, TextAlign::Center, p.text, p, window, cx);
            }
            Kind::List => {
                self.write(label, first, TextAlign::Left, p.muted, p, window, cx);
                for row in 1..shape.at.h - 1 {
                    let y = bounds.origin.y + px((row as f32 + 0.5) * line);
                    let bar = Bounds::new(
                        point(bounds.origin.x + px(self.cell), y),
                        size((bounds.size.width - px(self.cell * 2.)).max(px(1.)), px(2.)),
                    );
                    window.paint_quad(fill(bar, p.line_strong));
                }
            }
            Kind::Text => self.write(label, first, TextAlign::Left, p.text, p, window, cx),
            Kind::Input | Kind::Area => self.write(label, first, TextAlign::Left, p.muted, p, window, cx),
        }
    }

    #[allow(clippy::too_many_arguments, reason = "one text needs all of it")]
    fn write(
        &self,
        text: &str,
        room: Bounds<Pixels>,
        align: TextAlign,
        color: Hsla,
        _: Palette,
        window: &mut Window,
        cx: &mut App,
    ) {
        let font = (self.cell * 1.45).clamp(6., 13.);
        let inner = f32::from(room.size.width) - 8.;
        // About half as wide as high, on average.
        let text = fit(text, (inner / (font * 0.52)) as i32);
        if text.is_empty() {
            return;
        }
        let mut run = window.text_style().to_run(text.len());
        run.color = color;
        let shaped = window.text_system().shape_line(text.into(), px(font), &[run], None);
        let high = px(font * 1.3);
        let top = room.origin.y + (room.size.height - high) / 2.;
        let left = match align {
            TextAlign::Center => room.origin.x + ((room.size.width - shaped.width) / 2.).max(px(4.)),
            _ => room.origin.x + px(4.),
        };
        // A text that cannot be painted is only a missing label.
        shaped.paint(point(left, top), high, TextAlign::Left, None, window, cx).ok();
    }
}

impl Render for SketchView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let (measure, known) = (cx.entity().downgrade(), self.room);
        let ruler = canvas(
            move |bounds, _, cx| {
                let next = f32::from(bounds.size.width);
                if (next - known).abs() > 0.5 {
                    let measure = measure.clone();
                    cx.defer(move |cx| {
                        measure
                            .update(cx, |this, cx| {
                                this.room = next;
                                cx.notify();
                            })
                            .ok();
                    });
                }
            },
            |_, (), _, _| {},
        )
        .w_full()
        .h(px(0.));
        let side = self.sketch.rows as f32 * CELL_RATIO > self.sketch.cols as f32 && self.room > 480.;
        let preview = self.preview(p, cx);
        let inspector = self.inspector(p, cx);
        kit::page("sketch-page-scroll")
            .pt_2()
            .child(ruler)
            .child(self.tools(cx))
            .when(self.room > 0., |page| {
                let canvas = self.canvas(p, cx);
                if side {
                    return page.child(inspector).child(
                        h_flex()
                            .items_start()
                            .gap_3()
                            .child(canvas)
                            .child(div().flex_1().min_w_0().child(preview)),
                    );
                }
                page.child(canvas).child(inspector).child(preview)
            })
            .children(self.note.clone().map(|note| div().text_xs().text_color(p.coral).child(note)))
    }
}
