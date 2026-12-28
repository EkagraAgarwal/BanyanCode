//! Point at a picture: numbered marks over a screenshot, said in words the agent can follow.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use banyan_client::prompts::Size;
use banyan_client::prompts::picture::{self as marks, Mark, Spot, Tool, spot};
use banyan_scene::math::v2;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle, Entity, ExternalPaths, FocusHandle,
    Image, ImageFormat, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions,
    Pixels, Point, RenderImage, SharedString, Subscription, TextAlign, Window, canvas, div, fill, img, outline, point,
    px, size,
};

use super::{Desk, DeskEvent, Group, kit};
use crate::paint::Shapes;
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "picture",
    name: "Point at a picture",
    about: "Mark spots on a screenshot, write a note for each, and get words that say where they are.",
    group: Group::Write,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| PictureView::new(desk, window, cx)).into()
    },
});

/// The picture is never drawn higher than this, so the notes stay in reach.
const HIGHEST: f32 = 340.;
/// A bigger file would take too long to read and too much memory to show.
const MOST_BYTES: u64 = 40 * 1024 * 1024;

struct Loaded {
    path: PathBuf,
    image: Arc<RenderImage>,
    size: (u32, u32),
}

enum Drag {
    Draw { from: Spot, to: Spot },
    Move { ix: usize, from: Spot, before: Mark },
}

struct Noted {
    mark: Mark,
    input: Entity<InputState>,
    _changes: Subscription,
}

struct PictureView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    picture: Option<Loaded>,
    loading: bool,
    /// Counts the pictures asked for, so a slow one cannot replace a later one.
    asked: usize,
    marks: Vec<Noted>,
    selected: Option<usize>,
    tool: Tool,
    drag: Option<Drag>,
    over: Option<usize>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    room: f32,
    /// What went into the draft last.
    added: String,
    drafted: bool,
    note: Option<(SharedString, bool)>,
    _subscriptions: Vec<Subscription>,
}

impl PictureView {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe_in(&desk, window, |this, _, event, _, cx| {
            if matches!(event, DeskEvent::Draft) {
                this.look_at_draft(cx);
            }
        })];
        Self {
            desk,
            focus: cx.focus_handle(),
            picture: None,
            loading: false,
            asked: 0,
            marks: Vec::new(),
            selected: None,
            tool: Tool::Box,
            drag: None,
            over: None,
            bounds: Rc::default(),
            room: 0.,
            added: String::new(),
            drafted: false,
            note: None,
            _subscriptions: subscriptions,
        }
    }

    fn say(&mut self, note: impl Into<SharedString>, failed: bool, cx: &mut Context<Self>) {
        self.note = Some((note.into(), failed));
        cx.notify();
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| this.load(path, None, window, cx)).ok();
        })
        .detach();
    }

    /// Takes a copied picture or a copied file. Says whether there was one.
    fn paste(&mut self, item: Option<ClipboardItem>, window: &mut Window, cx: &mut Context<Self>) {
        for entry in item.iter().flat_map(|item| item.entries()) {
            match entry {
                ClipboardEntry::Image(image) => {
                    let ending = match image.format {
                        ImageFormat::Png => "png",
                        ImageFormat::Jpeg => "jpg",
                        ImageFormat::Webp => "webp",
                        ImageFormat::Gif => "gif",
                        ImageFormat::Bmp => "bmp",
                        _ => continue,
                    };
                    return self.keep(image.bytes.clone(), ending, window, cx);
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    if let Some(path) = paths.paths().first() {
                        return self.load(path.clone(), None, window, cx);
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }
        self.say("There is no picture to paste. Copy a screenshot first.", true, cx);
    }

    /// Writes a picture that has no file yet, because the draft can only hold a path.
    fn keep(&mut self, bytes: Vec<u8>, ending: &str, window: &mut Window, cx: &mut Context<Self>) {
        let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis());
        let path = marks::pasted(&self.desk.read(cx).folders(cx), millis, ending);
        self.load(path, Some(bytes), window, cx);
    }

    /// Reads a picture, or writes it first when it only exists as bytes.
    fn load(&mut self, path: PathBuf, bytes: Option<Vec<u8>>, window: &mut Window, cx: &mut Context<Self>) {
        let format = match marks::extension(&path) {
            Some("png") => ImageFormat::Png,
            Some("jpg" | "jpeg") => ImageFormat::Jpeg,
            Some("webp") => ImageFormat::Webp,
            Some("gif") => ImageFormat::Gif,
            Some("bmp") => ImageFormat::Bmp,
            _ => {
                let known = marks::EXTENSIONS.join(", ");
                return self.say(format!("This file cannot be shown. Choose one of these: {known}."), true, cx);
            }
        };
        self.asked += 1;
        self.loading = true;
        self.note = None;
        cx.notify();
        let (asked, saved, svg, file) = (self.asked, bytes.is_some(), cx.svg_renderer(), path.clone());
        let work = cx.background_executor().spawn(async move {
            let bytes = match bytes {
                Some(bytes) => {
                    if let Some(folder) = file.parent() {
                        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
                    }
                    std::fs::write(&file, &bytes).map_err(|error| error.to_string())?;
                    bytes
                }
                None => {
                    let size = std::fs::metadata(&file).map_err(|error| error.to_string())?.len();
                    if size > MOST_BYTES {
                        return Err("it is larger than 40 MB. Save a smaller copy and open that".to_owned());
                    }
                    std::fs::read(&file).map_err(|error| error.to_string())?
                }
            };
            Image::from_bytes(format, bytes)
                .to_image_data(svg)
                .map_err(|_| "it is damaged or not a picture. Choose another file".to_owned())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                if this.asked != asked {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(image) => this.show(path, image, saved, window, cx),
                    Err(error) => this.say(format!("The picture could not be opened: {error}."), true, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn show(
        &mut self,
        path: PathBuf,
        image: Arc<RenderImage>,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = image.size(0);
        let size = (i32::from(size.width).max(1) as u32, i32::from(size.height).max(1) as u32);
        if saved {
            let folder = path.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
            self.say(format!("The pasted picture was saved in {folder}, so the agent can open it."), false, cx);
        }
        if let Some(before) = self.picture.replace(Loaded { path, image, size }) {
            cx.drop_image(before.image, Some(window));
        }
        (self.marks, self.selected, self.drag, self.over) = (Vec::new(), None, None, None);
        self.added.clear();
        self.look_at_draft(cx);
        cx.notify();
    }

    fn passage(&self, cx: &App) -> String {
        let Some(picture) = &self.picture else { return String::new() };
        let directory = &self.desk.read(cx).state.read(cx).directory;
        let list: Vec<Mark> = self.marks.iter().map(|noted| noted.mark.clone()).collect();
        marks::passage(&marks::mention(&picture.path, directory), Some(picture.size), &list)
    }

    fn look_at_draft(&mut self, cx: &mut Context<Self>) {
        let drafted = !self.added.is_empty() && self.desk.read(cx).text(cx).contains(&self.added);
        if drafted != self.drafted {
            self.drafted = drafted;
            cx.notify();
        }
    }

    fn use_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passage = self.passage(cx);
        if passage.is_empty() {
            return;
        }
        let draft = self.desk.read(cx).text(cx);
        let newer = self.drafted.then(|| draft.replacen(&self.added, &passage, 1));
        self.desk.update(cx, |desk, cx| match newer {
            Some(draft) => desk.set_text(draft, window, cx),
            None => desk.add(&passage, window, cx),
        });
        self.added = passage;
        self.look_at_draft(cx);
        cx.notify();
    }

    fn add(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("What about this spot?"));
        let changes = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            let Some(ix) = this.marks.iter().position(|noted| noted.input == *input) else { return };
            match event {
                InputEvent::Change => {
                    this.marks[ix].mark.note = input.read(cx).value().to_string();
                    cx.notify();
                }
                InputEvent::Focus => {
                    this.selected = Some(ix);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                InputEvent::Blur => {}
            }
        });
        self.marks.push(Noted { mark, input: input.clone(), _changes: changes });
        self.selected = Some(self.marks.len() - 1);
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn remove(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.marks.len() {
            self.marks.remove(ix);
        }
        (self.selected, self.over, self.drag) = (None, None, None);
        cx.notify();
    }

    fn at(&self, position: Point<Pixels>) -> Spot {
        let bounds = self.bounds.get();
        spot(
            (position.x - bounds.origin.x) / bounds.size.width.max(px(1.)),
            (position.y - bounds.origin.y) / bounds.size.height.max(px(1.)),
        )
    }

    fn hit(&self, at: Spot) -> Option<usize> {
        let list: Vec<Mark> = self.marks.iter().map(|noted| noted.mark.clone()).collect();
        marks::hit(&list, at)
    }

    fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let at = self.at(event.position);
        // Only the selected mark moves, so a mark can be drawn inside another one.
        self.drag = match self.selected.filter(|&ix| self.hit(at) == Some(ix)) {
            Some(ix) => Some(Drag::Move { ix, from: at, before: self.marks[ix].mark.clone() }),
            None => Some(Drag::Draw { from: at, to: at }),
        };
        cx.notify();
    }

    fn dragged(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let at = self.at(position);
        match &mut self.drag {
            None => return,
            Some(Drag::Draw { to, .. }) => *to = at,
            Some(Drag::Move { ix, from, before }) => {
                if let Some(noted) = self.marks.get_mut(*ix) {
                    let note = std::mem::take(&mut noted.mark.note);
                    noted.mark = Mark { note, ..before.moved(at.x - from.x, at.y - from.y) };
                }
            }
        }
        cx.notify();
    }

    fn released(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Drag::Draw { from, to }) = self.drag.take() {
            match Mark::drawn(self.tool, from, to) {
                Some(mark) => self.add(mark, window, cx),
                None => self.selected = self.hit(from),
            }
        }
        cx.notify();
    }

    fn hovered(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let over = self.hit(self.at(event.position));
        if self.drag.is_none() && over != self.over {
            self.over = over;
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        let main = keys.modifiers.control || keys.modifiers.platform;
        match (keys.key.as_str(), self.selected) {
            ("v", _) if main => self.paste(cx.read_from_clipboard(), window, cx),
            ("delete" | "backspace", Some(ix)) => self.remove(ix, cx),
            ("escape", Some(_)) => {
                self.selected = None;
                cx.notify();
            }
            ("enter", Some(ix)) => self.marks[ix].input.update(cx, |input, cx| input.focus(window, cx)),
            (key @ ("left" | "right" | "up" | "down"), Some(ix)) => {
                let by = if keys.modifiers.shift { 0.05 } else { 0.005 };
                let (dx, dy) = match key {
                    "left" => (-by, 0.),
                    "right" => (by, 0.),
                    "up" => (0., -by),
                    _ => (0., by),
                };
                self.marks[ix].mark = self.marks[ix].mark.moved(dx, dy);
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn picture(&self, picture: &Loaded, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (own_w, own_h) = (picture.size.0 as f32, picture.size.1 as f32);
        // A small picture may grow to twice its size, no further, or it is only blur.
        let scale = (self.room / own_w).min(HIGHEST / own_h).min(2.);
        let drawn = match &self.drag {
            Some(Drag::Draw { from, to }) => Mark::drawn(self.tool, *from, *to),
            _ => None,
        };
        let mut shown: Vec<(Mark, String, bool)> = self
            .marks
            .iter()
            .enumerate()
            .map(|(ix, noted)| (noted.mark.clone(), (ix + 1).to_string(), self.selected == Some(ix)))
            .collect();
        shown.extend(drawn.map(|mark| (mark, (self.marks.len() + 1).to_string(), true)));
        let (known, this, dragging) = (self.bounds.clone(), cx.entity(), self.drag.is_some());
        let over = canvas(
            move |bounds, _, _| known.set(bounds),
            move |bounds, (), window, cx| {
                for (mark, number, selected) in &shown {
                    paint(mark, number, *selected, bounds, p, window, cx);
                }
                if !dragging {
                    return;
                }
                // A drag goes on when the pointer leaves the picture.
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
        .absolute()
        .size_full();
        let movable = self.over.is_some() && self.over == self.selected;
        div()
            .id("picture-canvas")
            .relative()
            .flex_none()
            .w(px((own_w * scale).max(1.)))
            .h(px((own_h * scale).max(1.)))
            .cursor(if movable { CursorStyle::OpenHand } else { CursorStyle::Crosshair })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_mouse_move(cx.listener(Self::hovered))
            .child(img(picture.image.clone()).size_full())
            .child(over)
    }

    fn row(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let noted = &self.marks[ix];
        let kind = if noted.mark.tool == Tool::Box { "Box" } else { "Arrow" };
        let selected = self.selected == Some(ix);
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .w(px(56.))
                    .flex_none()
                    .text_sm()
                    .text_color(if selected { p.lime } else { p.muted })
                    .child(format!("{}. {kind}", ix + 1)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&noted.input).small().aria_label(format!("Note for spot {}", ix + 1))),
            )
            .child(
                Button::new(("picture-remove", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip("Remove this mark")
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(ix, cx))),
            )
    }

    fn top(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tools = [(Tool::Box, "Box", "picture-box"), (Tool::Arrow, "Arrow", "picture-arrow")];
        let demo = self.desk.read(cx).state.read(cx).demo.is_some();
        let some = self.picture.is_some();
        kit::bar()
            .gap_1()
            .child(
                Button::new("picture-open")
                    .small()
                    .label(if some { "Open another" } else { "Open a picture" })
                    .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
            )
            .child(
                Button::new("picture-paste")
                    .small()
                    .label("Paste")
                    .tooltip("Use the picture in the clipboard. It is saved as a file first.")
                    .on_click(cx.listener(|this, _, window, cx| this.paste(cx.read_from_clipboard(), window, cx))),
            )
            .when(demo && !some, |bar| {
                bar.child(Button::new("picture-sample").small().label("Try a sample").on_click(cx.listener(
                    |this, _, window, cx| {
                        let path = this.desk.read(cx).folders(cx).shared.join("pictures").join("sample.bmp");
                        this.load(path, Some(marks::sample()), window, cx);
                    },
                )))
            })
            .when(some, |bar| {
                bar.child(div().flex_1()).children(tools.map(|(tool, name, id)| {
                    Button::new(id)
                        .ghost()
                        .small()
                        .label(name)
                        .selected(self.tool == tool)
                        .tooltip(if tool == Tool::Box { "Drag a box around a spot" } else { "Drag to a spot" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tool = tool;
                            cx.notify();
                        }))
                }))
            })
    }

    fn result(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let passage = self.passage(cx);
        let same = self.drafted && self.added == passage;
        let label = match (same, self.drafted) {
            (true, _) => "In the draft",
            (false, true) => "Update the draft",
            (false, false) => "Use this",
        };
        v_flex()
            .gap_2()
            .min_w_0()
            .child(
                kit::bar()
                    .child(kit::heading("What the agent reads"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(p.muted)
                            .child(Size::of(&passage).label()),
                    )
                    .child(
                        Button::new("picture-use")
                            .primary()
                            .small()
                            .label(label)
                            .disabled(same)
                            .tooltip("Put this at the end of the draft")
                            .on_click(cx.listener(|this, _, window, cx| this.use_it(window, cx))),
                    ),
            )
            .child(kit::quote(passage, p, cx))
            .into_any_element()
    }
}

fn paint(
    mark: &Mark,
    number: &str,
    selected: bool,
    page: Bounds<Pixels>,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let color = if selected { p.lime } else { p.coral };
    let (wide, high) = (f32::from(page.size.width), f32::from(page.size.height));
    let (from, to) = (v2(mark.from.x * wide, mark.from.y * high), v2(mark.to.x * wide, mark.to.y * high));
    if mark.tool == Tool::Box {
        let bounds = Bounds::new(
            page.origin + point(px(from.x), px(from.y)),
            size(px((to.x - from.x).max(1.)), px((to.y - from.y).max(1.))),
        );
        // The dark line around keeps the mark readable on any picture.
        let around = Bounds::new(
            bounds.origin - point(px(1.), px(1.)),
            size(bounds.size.width + px(2.), bounds.size.height + px(2.)),
        );
        window.paint_quad(outline(around, p.bg, Default::default()).border_widths(px(4.)));
        window.paint_quad(outline(bounds, color, Default::default()).border_widths(px(2.)));
    } else {
        let mut arrow = Shapes::new(page.origin, p);
        let along = (to - from).normalized();
        let side = along.perp();
        let neck = to - along * 11.;
        for (wider, color) in [(2., p.bg), (0., color)] {
            arrow.line(from, neck, 2.5 + wider, color);
            let (tip, wing) = (to + along * (wider * 0.8), 6. + wider);
            let back = neck - along * (wider * 0.5);
            arrow.face([tip, back + side * wing, back - side * wing, tip], color);
        }
        arrow.paint(window);
    }
    // The number stands at the start of the mark and stays on the picture.
    let badge = Bounds::new(
        page.origin
            + point(px((from.x - 9.).clamp(0., (wide - 18.).max(0.))), px((from.y - 9.).clamp(0., (high - 18.).max(0.)))),
        size(px(18.), px(18.)),
    );
    window.paint_quad(fill(badge, color).corner_radii(px(9.)));
    let mut run = window.text_style().to_run(number.len());
    run.color = p.bg;
    let line = window.text_system().shape_line(number.to_owned().into(), px(11.), &[run], None);
    let at = point(badge.origin.x + (px(18.) - line.width) / 2., badge.origin.y + px(1.));
    // A number that cannot be painted leaves its mark in place.
    line.paint(at, px(16.), TextAlign::Left, None, window, cx).ok();
}

impl Render for PictureView {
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
        let rows: Vec<_> = (0..self.marks.len()).map(|ix| self.row(ix, p, cx)).collect();
        let shown = self.picture.as_ref().filter(|_| self.room > 0.).map(|picture| self.picture(picture, p, cx));
        let hint = if self.loading {
            "Reading the picture."
        } else {
            "Open a screenshot, paste one, or drop a file here. Then drag over it to mark what you mean."
        };
        kit::page("picture-page")
            .pt_2()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .drag_over::<ExternalPaths>(move |page, _, _, _| page.bg(p.raised))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if let Some(path) = paths.paths().first() {
                    this.load(path.clone(), None, window, cx);
                }
            }))
            .child(ruler)
            .child(self.top(cx))
            .children(self.note.clone().map(|(note, failed)| {
                div().text_xs().text_color(if failed { p.coral } else { p.muted }).child(note)
            }))
            .when(self.picture.is_none(), |page| page.child(kit::empty(hint, p)))
            .children(shown)
            .when(self.picture.is_some(), |page| {
                page.when(rows.is_empty(), |page| {
                    page.child(kit::small(
                        "Drag over the picture to mark a spot. The file itself is not changed.",
                        p,
                    ))
                })
                .children(rows)
                .child(self.result(p, cx))
            })
    }
}
