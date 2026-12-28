//! A guided tour of the code city: a few stops, each a fact from the code graph with the files it is about.

use std::collections::HashMap;
use std::rc::Rc;

use banyan_client::lab::atlas::Atlas;
use banyan_client::lab::tour::{self, Churn, Kind, Row, Stop, Tour};
use banyan_scene::Camera;
use banyan_scene::anim::Follow;
use banyan_scene::math::{Rng, V2, v2, v3};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, FocusHandle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ScrollEvent, SharedString, Subscription, Task, Window, div, px,
};

use super::eye::{Eye, PITCH, YAW};
use super::library::{Load, Town};
use super::{Kit, LabView, parts};
use crate::paint::{Shapes, mix};
use crate::settings::Settings;
use crate::theme::Palette;
use crate::views::map::city::{self, City, Shape};

pub const VIEW: LabView = LabView {
    id: "tour",
    name: "Guided tour",
    about: "Walks you through an unfamiliar project in up to eight stops: where it starts, what everything leans on, which files are knotted together, and what to read first.",
    icon: "icons/signpost.svg",
    open: |kit, window, cx| cx.new(|cx| TourView::new(kit, window, cx)).into(),
};

/// Room the card takes at the right edge, in pixels.
const CARD: f32 = 356.0;
const LINES: usize = 160;

struct TourView {
    kit: Kit,
    focus: FocusHandle,
    eye: Eye,
    town: Load<Town>,
    /// The tour with the atlas it was made from, and how many files use each file.
    tour: Option<Rc<Told>>,
    _task: Option<Task<()>>,
    at: usize,
    /// The stop before this one, whose colours fade out.
    was: usize,
    fade: Follow,
    fitted: bool,
    picked: Vec<u32>,
    hover: Option<u32>,
    copied: bool,
    picture: Rc<Vec<Shape>>,
    blocks: Vec<Block>,
    labels: Vec<Label>,
    _subscriptions: Vec<Subscription>,
}

struct Told {
    tour: Tour,
    used: Vec<u32>,
    most: u32,
}

struct Block {
    file: u32,
    foot: V2,
    roof: V2,
    half: f32,
}

struct Label {
    at: V2,
    text: SharedString,
    strong: bool,
}

impl TourView {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&kit.library, |view, _, cx| view.load(cx)),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut view = Self {
            kit,
            focus,
            eye: Eye::new(YAW, PITCH),
            town: Load::Idle,
            tour: None,
            _task: None,
            at: 0,
            was: 0,
            fade: Follow::at(1.0),
            fitted: false,
            picked: Vec::new(),
            hover: None,
            copied: false,
            picture: Rc::default(),
            blocks: Vec::new(),
            labels: Vec::new(),
            _subscriptions: subscriptions,
        };
        view.load(cx);
        view
    }

    /// Works the tour out again when the library has something new.
    fn load(&mut self, cx: &mut Context<Self>) {
        let (town, history, demo) =
            self.kit.library.update(cx, |library, cx| (library.town(cx), library.history(cx), library.is_demo(cx)));
        self.town = town.clone();
        self.tour = None;
        cx.notify();
        let Some(town) = town.ready().cloned() else { return };
        if matches!(history, Load::Idle | Load::Loading) {
            return;
        }
        let mut churn = Vec::new();
        if let Some(history) = history.ready() {
            churn = vec![None; town.atlas.files.len()];
            for (path, record) in history.records(usize::MAX) {
                if let Some(slot) = town.file_at(&path).and_then(|file| churn.get_mut(file as usize)) {
                    *slot = Some(Churn { commits: record.commits, lines: record.churn });
                }
            }
        }
        let atlas = Atlas { files: town.atlas.files.clone(), links: town.atlas.links.clone(), ..Default::default() };
        let work = cx.background_executor().spawn(async move {
            let atlas = if demo { tour::demo(&atlas) } else { atlas };
            let mut used = vec![0; atlas.files.len()];
            atlas.links.iter().for_each(|link| used[link.to as usize] += 1);
            let most = used.iter().copied().max().unwrap_or(0);
            Told { tour: Tour::new(&atlas, &churn), used, most }
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let told = work.await;
            this.update(cx, |view, cx| {
                view.tour = Some(Rc::new(told));
                (view.at, view.was, view.fitted) = (0, 0, false);
                view.picked.clear();
                cx.notify();
            })
            .ok();
        }));
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        let Some(told) = &self.tour else { return };
        let to = to.min(told.tour.stops.len().saturating_sub(1));
        if to != self.at {
            (self.was, self.at) = (self.at, to);
            self.fade.snap(0.0);
            self.fade.target = 1.0;
        }
        self.picked.clear();
        self.frame();
        cx.notify();
    }

    fn pick(&mut self, files: Vec<u32>, cx: &mut Context<Self>) {
        self.picked = files;
        self.frame();
        cx.notify();
    }

    /// Points the camera at what this stop is about, in the part of the view the card leaves free.
    fn frame(&mut self) {
        let (Some(town), Some(told)) = (self.town.ready(), &self.tour) else { return };
        let Some(stop) = told.tour.stops.get(self.at) else { return };
        let all: Vec<u32> = (0..town.atlas.files.len() as u32).collect();
        let main: Vec<u32> = stop.lit.iter().filter(|(_, share)| *share < 0.5).map(|(file, _)| *file).collect();
        let whole = matches!(stop.kind, Kind::Land | Kind::Layers);
        let files = match (&self.picked, whole) {
            (picked, _) if !picked.is_empty() => picked,
            (_, true) => &all,
            _ => &main,
        };
        let spots = |files: &[u32]| {
            let spots = files.iter().filter_map(|file| {
                let node = town.graph.nodes.get(*town.node.get(*file as usize)? as usize)?;
                let around = node.radius * 5.0;
                Some([(-around, -around), (around, around)].map(|(x, y)| v3(node.at.x + x, 0.0, node.at.y + y)))
            });
            spots.flatten().collect::<Vec<_>>()
        };
        let camera = &mut self.eye.camera;
        let full = camera.viewport;
        camera.viewport.x = (full.x - CARD).max(200.0);
        camera.fit(spots(&all), 56.0);
        let widest = camera.zoom.target;
        camera.fit(spots(files), 90.0);
        camera.zoom.target = camera.zoom.target.min(widest * 3.2);
        camera.viewport = full;
        // The free part lies left of the middle, so the camera looks a little to the right of the files.
        let mut there: Camera = camera.clone();
        for follow in there.focus.iter_mut().chain([&mut there.yaw, &mut there.pitch, &mut there.zoom]) {
            follow.snap(follow.target);
        }
        let aside = there.ground(full * 0.5 + v2(CARD * 0.5, 0.0)) - there.ground(full * 0.5);
        for (follow, by) in camera.focus.iter_mut().zip([aside.x, aside.y, aside.z]) {
            follow.target += by;
        }
    }

    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let effects = Settings::get(cx).effects;
        let passed = self.eye.tick();
        if !effects.three_d {
            (self.eye.camera.yaw.target, self.eye.camera.pitch.target) = (YAW, PITCH);
        }
        if !self.eye.placed() || self.tour.is_none() {
            return;
        }
        let first = !std::mem::replace(&mut self.fitted, true);
        if first {
            self.frame();
        }
        let passed = if first || !effects.motion { 10.0 } else { passed };
        let turning = self.eye.camera.step(passed);
        let fading = self.fade.step(passed, 4.0);
        self.draw(Palette::of(cx));
        if (turning || fading) && effects.motion {
            window.request_animation_frame();
        }
    }

    fn draw(&mut self, p: Palette) {
        let (Some(town), Some(told)) = (self.town.ready().cloned(), self.tour.clone()) else { return };
        let (Some(stop), Some(was)) = (told.tour.stops.get(self.at), told.tour.stops.get(self.was)) else { return };
        let camera = &self.eye.camera;
        let (zoom, size) = (camera.zoom.value, camera.viewport);
        let node = |file: u32| &town.graph.nodes[town.node[file as usize] as usize];
        let ground = |file: u32| v2(node(file).at.x, node(file).at.y);
        let far = |at: V2| camera.depth(v3(at.x, 0.0, at.y));
        let inside = |at: V2, room: f32| at.x > -room && at.y > -room && at.x < size.x + room && at.y < size.y + room;
        let mut city = City::new(camera);

        let mut plates: Vec<_> =
            town.graph.clusters.iter().map(|plate| (v2(plate.center.x, plate.center.y), plate)).collect();
        plates.sort_by(|a, b| a.1.depth.cmp(&b.1.depth).then(far(b.0).total_cmp(&far(a.0))));
        for (middle, plate) in &plates {
            if inside(city.at(*middle, 0.0), plate.radius * zoom) {
                let color = mix(p.bg, folder_color(&p, &plate.path), 0.12);
                city.plate(*middle, plate.radius, (plate.radius * 0.08).min(9.0 / zoom), color);
            }
        }

        let share = |stop: &Stop| -> HashMap<u32, f32> { stop.lit.iter().copied().collect() };
        let (now, before) = (share(stop), share(was));
        let color = |file: u32| {
            let quiet = mix(folder_color(&p, &town.graph.clusters[node(file).cluster as usize].path), p.bg, 0.72);
            let of =
                |stop: &Stop, lit: &HashMap<u32, f32>| lit.get(&file).map_or(quiet, |share| ink(&p, stop.kind, *share));
            mix(of(was, &before), of(stop, &now), self.fade.value)
        };
        let half = |file: u32| node(file).radius * 0.58;
        let floors =
            |file: u32| 1 + (6.0 * (told.used[file as usize] as f32 / told.most.max(1) as f32).sqrt()).round() as usize;
        let mut files: Vec<u32> =
            (0..town.atlas.files.len() as u32).filter(|file| inside(city.at(ground(*file), 0.0), 80.0)).collect();
        files.sort_by(|a, b| far(ground(*b)).total_cmp(&far(ground(*a))));
        for file in &files {
            let mark = if self.picked.contains(file) && self.picked.len() == 1 {
                p.text
            } else if now.get(file) == Some(&0.0) && stop.kind != Kind::Layers {
                ink(&p, stop.kind, 0.0)
            } else {
                continue;
            };
            city.outline(ground(*file), half(*file) + 4.0 / zoom, 1.5, mix(p.bg, mark, self.fade.value));
        }
        self.blocks.clear();
        for file in &files {
            let (middle, half, floors) = (ground(*file), half(*file), floors(*file));
            city.tower(middle, half, 0.0, &vec![color(*file); floors]);
            let roof = city.at(middle, half * 2.0 * floors as f32);
            self.blocks.push(Block { file: *file, foot: city.at(middle, 0.0), roof, half: half * zoom });
        }
        // The lines of a stop arrive one after another.
        let shown = (stop.lines.len().min(LINES) as f32 * self.fade.value).ceil() as usize;
        let wide = if matches!(stop.kind, Kind::Knots | Kind::Reading) { 2.5 } else { 1.2 };
        for (from, to) in stop.lines.iter().take(shown) {
            let end = |file: u32| (ground(file), half(file) * 2.0 * floors(file) as f32);
            city.arc(end(*from), end(*to), wide, ink(&p, stop.kind, 0.15));
        }
        self.labels = self.names(stop, &town, &city);
        self.picture = Rc::new(city.shapes);
    }

    /// Names the files of the stop, then folders, leaving out what would cover a name already there.
    fn names(&self, stop: &Stop, town: &Town, city: &City) -> Vec<Label> {
        let size = self.eye.camera.viewport;
        let mut labels: Vec<Label> = Vec::new();
        let mut place = |at: V2, text: &str, strong: bool| {
            let half = width(text) * 0.5;
            let clear = |other: &Label| {
                (other.at.x - at.x).abs() > half + width(&other.text) * 0.5 + 8.0 || (other.at.y - at.y).abs() > 17.0
            };
            let inside = at.x - half > 6.0 && at.x + half < size.x - CARD && at.y > 12.0 && at.y < size.y - 12.0;
            if inside && labels.iter().all(clear) {
                labels.push(Label { at, text: text.to_owned().into(), strong });
            }
        };
        let blocks: HashMap<u32, &Block> = self.blocks.iter().map(|block| (block.file, block)).collect();
        let main = stop.rows.iter().filter(|row| row.files.len() == 1).flat_map(|row| row.files.iter().copied());
        let main: Vec<u32> = main.collect();
        let more =
            stop.lit.iter().filter(|(_, share)| *share == 0.0 && stop.kind != Kind::Layers).map(|(file, _)| *file);
        let picked = self.picked.iter().copied().filter(|_| self.picked.len() == 1);
        for file in self.hover.into_iter().chain(picked).chain(main.iter().copied()).chain(more) {
            let Some(block) = blocks.get(&file) else { continue };
            let path = &town.atlas.files[file as usize].path;
            let mut text = path.rsplit('/').next().unwrap_or(path).to_owned();
            if stop.kind == Kind::Reading
                && let Some(place) = main.iter().position(|known| *known == file)
            {
                text = format!("{}. {text}", place + 1);
            }
            place(block.roof - v2(0.0, block.half * 0.7 + 10.0), &text, true);
        }
        let centre = size * 0.5;
        let near = self.eye.camera.ground(centre + v2(0.0, 1.0)) - self.eye.camera.ground(centre);
        let near = v2(near.x, near.z).normalized();
        let mut plates: Vec<_> = town.graph.clusters.iter().collect();
        plates.sort_by_key(|plate| std::cmp::Reverse(plate.members.len()));
        for plate in plates {
            let edge = v2(plate.center.x, plate.center.y) + near * plate.radius;
            place(city.at(edge, 0.0) + v2(0.0, 12.0), &plate.label, false);
        }
        labels
    }

    fn hit(&self, at: V2) -> Option<u32> {
        let near = |block: &&Block| {
            let slack = block.half.max(5.0);
            (at.x - block.foot.x).abs() < slack * 1.3 && at.y > block.roof.y - slack && at.y < block.foot.y + slack
        };
        self.blocks.iter().rev().find(near).map(|block| block.file)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.eye.down(event);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let turns = event.pressed_button == Some(MouseButton::Right) && Settings::get(cx).effects.three_d;
        if self.eye.moved(event, turns) {
            return cx.notify();
        }
        let hover = self.hit(self.eye.local(event.position));
        if self.hover != hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.eye.up(event) else { return };
        match self.hit(at) {
            Some(file) => self.pick(vec![file], cx),
            None if !self.picked.is_empty() => self.pick(Vec::new(), cx),
            None => {}
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "right" | "pagedown" => self.go(self.at + 1, cx),
            "left" | "pageup" => self.go(self.at.saturating_sub(1), cx),
            "home" => self.go(0, cx),
            "end" => self.go(usize::MAX, cx),
            "escape" => self.pick(Vec::new(), cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(told) = &self.tour else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(told.tour.markdown()));
        self.copied = true;
        cx.notify();
    }

    fn card(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let told = self.tour.as_ref()?;
        let stop = told.tour.stops.get(self.at)?;
        let last = told.tour.stops.len() - 1;
        let rows = stop.rows.iter().enumerate().map(|(ix, row)| self.row(p, stop, ix, row, cx));
        let dots = told.tour.stops.iter().enumerate().map(|(ix, stop)| {
            let here = ix == self.at;
            div()
                .id(("tour-dot", ix))
                .p_1()
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(stop_title(ix, stop.title)).build(window, cx)
                })
                .child(
                    div()
                        .size(px(8.))
                        .rounded_full()
                        .bg(if here { p.lime } else { p.line_strong })
                        .hover(|dot| dot.bg(if here { p.lime } else { p.muted })),
                )
                .on_click(cx.listener(move |view, _, _, cx| view.go(ix, cx)))
        });
        let head = h_flex()
            .justify_between()
            .child(div().text_xs().text_color(p.muted).child(format!("Stop {} of {}", self.at + 1, last + 1)))
            .child(
                Button::new("tour-copy")
                    .ghost()
                    .xsmall()
                    .icon(Icon::empty().path(if self.copied { "icons/check.svg" } else { "icons/copy.svg" }))
                    .label(if self.copied { "Copied" } else { "Copy as text" })
                    .tooltip("Copy the whole tour as Markdown")
                    .on_click(cx.listener(|view, _, _, cx| view.copy(cx))),
            );
        let foot = h_flex()
            .pt_1()
            .justify_between()
            .child(
                Button::new("tour-back")
                    .small()
                    .label("Back")
                    .disabled(self.at == 0)
                    .on_click(cx.listener(|view, _, _, cx| view.go(view.at.saturating_sub(1), cx))),
            )
            .child(h_flex().children(dots))
            .child(
                Button::new("tour-next")
                    .small()
                    .primary()
                    .label("Next")
                    .disabled(self.at == last)
                    .on_click(cx.listener(|view, _, _, cx| view.go(view.at + 1, cx))),
            );
        let body = v_flex()
            .gap_2()
            .child(div().text_base().font_semibold().child(stop.title))
            .children(stop.text.iter().map(|text| div().text_color(p.text).child(text.clone())))
            .child(v_flex().pt_1().children(rows));
        Some(
            parts::card(p)
                .absolute()
                .top_3()
                .right_3()
                .w(px(CARD - 24.0))
                .max_h(px((self.eye.size().y - 24.0).max(200.0)))
                .occlude()
                .child(head)
                .child(div().id("tour-text").flex_1().min_h_0().overflow_y_scrollbar().child(body))
                .children(self.picked_file(p, cx))
                .child(foot)
                .into_any_element(),
        )
    }

    fn row(&self, p: Palette, stop: &Stop, ix: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let files = row.files.clone();
        let is_file = files.len() == 1 && !matches!(stop.kind, Kind::Land | Kind::Layers);
        let name = if is_file { row.name.rsplit('/').next().unwrap_or(&row.name) } else { &row.name };
        let mark = match stop.kind {
            Kind::Layers => {
                let shares: HashMap<u32, f32> = stop.lit.iter().copied().collect();
                let sum: f32 = files.iter().filter_map(|file| shares.get(file)).sum();
                Some(ink(&p, stop.kind, sum / files.len().max(1) as f32))
            }
            _ => None,
        };
        let number = (stop.kind == Kind::Reading).then(|| format!("{}.", ix + 1));
        h_flex()
            .id(("tour-row", ix))
            .px_2()
            .mx(px(-8.))
            .py_1()
            .gap_2()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .when(self.picked == files, |row| row.bg(p.lifted))
            .children(mark.map(|color| div().size(px(9.)).flex_none().rounded(px(2.)).bg(color)))
            .children(number.map(|number| div().text_color(p.muted).child(number)))
            .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
            .child(div().flex_none().text_xs().text_color(p.muted).child(row.note.clone()))
            .on_click(cx.listener(move |view, _, _, cx| {
                let again = view.picked == files;
                view.pick(if again { Vec::new() } else { files.clone() }, cx);
            }))
            .into_any_element()
    }

    /// The file the user flew to, with a way to ask about it.
    fn picked_file(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let [file] = self.picked[..] else { return None };
        let (town, told) = (self.town.ready()?, self.tour.as_ref()?);
        let path = town.atlas.files.get(file as usize)?.path.clone();
        let used = told.used.get(file as usize).copied().unwrap_or(0);
        let asked = path.clone();
        Some(
            v_flex()
                .pt_2()
                .gap_2()
                .border_t_1()
                .border_color(p.line)
                .child(div().text_xs().truncate().child(path))
                .child(
                    h_flex()
                        .justify_between()
                        .child(div().text_xs().text_color(p.muted).child(match used {
                            0 => "No file uses it".to_owned(),
                            1 => "Used by 1 file".to_owned(),
                            many => format!("Used by {many} files"),
                        }))
                        .child(Button::new("tour-ask").xsmall().label("Ask about this file").on_click(cx.listener(
                            move |view, _, _, cx| view.kit.state.update(cx, |state, cx| state.ask(&asked, cx)),
                        ))),
                )
                .into_any_element(),
        )
    }

    fn legend(&self, p: Palette) -> Option<AnyElement> {
        let kind = self.tour.as_ref()?.tour.stops.get(self.at)?.kind;
        let rows: &[(f32, &str)] = match kind {
            Kind::Land => &[(0.0, "The biggest folder")],
            Kind::Start => &[(0.0, "Entry point, with what it uses")],
            Kind::Layers => &[(0.0, "Top layer"), (0.5, "Middle"), (1.0, "Bottom, uses nothing")],
            Kind::Leaned => &[(0.0, "The file"), (0.4, "Uses it"), (1.0, "Many steps away")],
            Kind::Knots => &[(0.0, "In the loop")],
            Kind::Unused => &[(0.0, "No file uses it")],
            Kind::Risk => &[(0.0, "The file"), (0.6, "Uses it")],
            Kind::Reading => &[(0.0, "Read this"), (0.7, "One step away from it")],
        };
        Some(
            parts::card(p)
                .absolute()
                .left_3()
                .bottom_3()
                .py_2()
                .gap_1()
                .children(rows.iter().map(|(share, text)| parts::legend(p, ink(&p, kind, *share), *text)))
                .child(div().text_xs().text_color(p.muted).child("Taller: used by more files"))
                .into_any_element(),
        )
    }
}

impl Render for TourView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.step(window, cx);
        let waiting = parts::town_message(p, &self.town, &self.kit.library).or_else(|| {
            self.tour
                .is_none()
                .then(|| parts::message(p, "Reading the git history and planning the tour.").into_any_element())
        });
        if let Some(waiting) = waiting {
            return div().size_full().child(waiting).into_any_element();
        }
        let picture = self.picture.clone();
        let scene = self.eye.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            city::paint(&picture, &mut shapes);
            shapes.paint(window);
        });
        let labels = self.labels.iter().map(|label| {
            let wide = width(&label.text) + 24.0;
            div()
                .absolute()
                .left(px(label.at.x - wide * 0.5))
                .top(px(label.at.y - 9.0))
                .w(px(wide))
                .text_center()
                .text_xs()
                .whitespace_nowrap()
                .text_color(if label.strong { p.text } else { p.muted })
                .when(label.strong, |text| text.font_semibold())
                .child(label.text.clone())
        });
        div()
            .id("tour")
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|view, _, _, _| view.eye.cancel()))
            .on_mouse_up_out(MouseButton::Right, cx.listener(|view, _, _, _| view.eye.cancel()))
            .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| {
                view.eye.scroll(event);
                cx.notify();
            }))
            .child(scene)
            .children(labels)
            .children(self.legend(p))
            .children(self.card(p, cx))
            .into_any_element()
    }
}

fn stop_title(ix: usize, title: &str) -> String {
    format!("{}. {title}", ix + 1)
}

/// What a file of a stop is painted in; `share` runs from the files it is about to those farthest from it.
fn ink(p: &Palette, kind: Kind, share: f32) -> Hsla {
    let main = match kind {
        Kind::Layers => return mix(p.amber, p.sky, share),
        Kind::Risk if share > 0.0 => return mix(p.amber, p.bg, 0.25),
        Kind::Land | Kind::Leaned | Kind::Reading => p.lime,
        Kind::Start => p.leaf,
        Kind::Unused => p.amber,
        Kind::Knots | Kind::Risk => p.coral,
    };
    mix(main, p.bg, share * 0.7)
}

/// The same quiet folder colours as the code map.
fn folder_color(p: &Palette, folder: &str) -> Hsla {
    let hues = [p.leaf, p.sky, p.violet, p.amber, p.bark, p.moss, p.accent, p.coral];
    let pick = Rng::from_text(folder).unit() * hues.len() as f32;
    mix(hues[pick as usize % hues.len()], p.line_strong, 0.62)
}

/// About how wide a name is on screen, in pixels.
fn width(text: &str) -> f32 {
    text.chars().count() as f32 * 6.8
}
