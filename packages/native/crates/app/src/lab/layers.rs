//! City layers: the code city with a free choice of what height and colour stand for.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use banyan_client::lab::history::Record;
use banyan_client::lab::layers::{Facts, Layer, Look, Measure, Step, Tone, agent_names, files, landed, plural};
use banyan_client::lab::touches::{Touch, touches};
use banyan_client::{Change, ToolKind};
use banyan_scene::lab::layers::{Room, Spot, floors, pick};
use banyan_scene::math::{V2, v2, v3};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent, SharedString,
    Subscription, Task, Window, div, px,
};

use super::eye::{Eye, PITCH, YAW};
use super::library::{Load, Town};
use super::{Kit, LabView, parts};
use crate::paint::{Shapes, mix};
use crate::settings::Settings;
use crate::state::{Signal, now};
use crate::theme::Palette;
use crate::views::map::city::{self, City, Shape};
use crate::words;

pub const VIEW: LabView = LabView {
    id: "layers",
    name: "City layers",
    about: "Compare any two facts about your files. Pick what height shows and what colour shows, and read which files stand out on both.",
    icon: "icons/layers.svg",
    open: |kit, window, cx| cx.new(|cx| Layers::new(kit, window, cx)).into(),
};

/// A question, and the two measures that answer it: height, then colour.
const QUESTIONS: [(&str, Measure, Measure); 6] = [
    ("What is risky?", Measure::Churn, Measure::Tested),
    ("Who knows this?", Measure::UsedBy, Measure::LastAuthor),
    ("What is forgotten?", Measure::UsedBy, Measure::Age),
    ("What did the agents skip?", Measure::Uncommitted, Measure::Touched),
    ("What is not committed yet?", Measure::Uncommitted, Measure::Tested),
    ("Who worked where?", Measure::UsedBy, Measure::LastAgent),
];
/// Side of a block, for a file of radius 1.
const SIDE: f32 = 1.16;
const LOOKS: usize = 8;

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Height,
    Colour,
}

type Records = Arc<HashMap<String, Record>>;
type Lines = Result<HashMap<String, u32>, String>;

struct Layers {
    kit: Kit,
    eye: Eye,
    height: Measure,
    colour: Measure,
    /// Only files on this step keep their colour.
    filter: Option<(Axis, u8)>,
    town: Load<Town>,
    /// Records of the commits up to a number of them.
    records: Option<(usize, Records)>,
    touches: Vec<Touch>,
    facts: Option<Facts>,
    layers: [Result<Layer, String>; 2],
    looks: Vec<Look>,
    uncommitted: Lines,
    /// Edits known when the uncommitted changes were last asked for.
    asked: Option<usize>,
    /// Floors of each file as drawn now, on their way to what the measure says.
    rising: Vec<f32>,
    /// The session or the project changed.
    stale: bool,
    /// The picture no longer shows what is chosen.
    dirty: bool,
    fitted: bool,
    picture: Rc<Vec<Shape>>,
    spots: Vec<Spot>,
    names: Vec<(V2, SharedString, bool)>,
    hover: Option<(u32, V2)>,
    selected: Option<u32>,
    _task: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

impl Layers {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.subscribe(&kit.state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Inbox(_) | Change::Catalog) => {}
                Signal::Active | Signal::Connection | Signal::Store(Change::Files) => {
                    this.asked = None;
                    this.refresh(cx);
                }
                Signal::Store(_) | Signal::Playhead => this.refresh(cx),
                _ => {}
            }),
            cx.observe(&kit.library, |this, _, cx| this.refresh(cx)),
            cx.observe_global_in::<Settings>(window, |this, _, cx| {
                this.dirty = true;
                cx.notify();
            }),
        ];
        Self {
            kit,
            eye: Eye::new(YAW, PITCH),
            height: QUESTIONS[0].1,
            colour: QUESTIONS[0].2,
            filter: None,
            town: Load::Idle,
            records: None,
            touches: Vec::new(),
            facts: None,
            layers: [Ok(Layer::default()), Ok(Layer::default())],
            looks: Vec::new(),
            uncommitted: Err("Reading the uncommitted changes.".into()),
            asked: None,
            rising: Vec::new(),
            stale: true,
            dirty: true,
            fitted: false,
            picture: Rc::default(),
            spots: Vec::new(),
            names: Vec::new(),
            hover: None,
            selected: None,
            _task: None,
            _subscriptions: subscriptions,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    /// Reads the shared data again and sorts the files anew when something in it changed.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (town, history) = self.kit.library.update(cx, |library, cx| (library.town(cx), library.history(cx)));
        let known = matches!((&self.town, &town), (Load::Ready(a), Load::Ready(b)) if Rc::ptr_eq(a, b));
        self.town = town;
        let Some(town) = self.town.ready().cloned() else { return };
        if !known {
            (self.fitted, self.selected, self.hover, self.facts) = (false, None, None, None);
        }
        let state = self.kit.state.read(cx);
        let moment = state.moment();
        let sessions = state.family();
        let found = landed(&state.store, touches(&state.store, &sessions, Some(moment)));
        let agents = agent_names(&state.store, &sessions);
        let edits = found.iter().filter(|touch| touch.kind == ToolKind::Edit && touch.ended.is_some()).count();
        if self.asked != Some(edits) {
            self.asked = Some(edits);
            self.read_uncommitted(&town, cx);
        }
        let before = self.records.as_ref().map(|(upto, _)| *upto);
        let records = match &history {
            Load::Ready(history) => {
                let upto = history.commits.partition_point(|commit| commit.at <= moment);
                let known = self.records.take().filter(|(known, _)| *known == upto);
                Ok(self.records.insert(known.unwrap_or_else(|| (upto, Arc::new(history.records(upto))))).1.clone())
            }
            other => {
                self.records = None;
                Err(match other {
                    Load::Empty => "This project has no commits yet.".to_owned(),
                    Load::Failed(why) => format!("Could not read the git history from this machine: {why}"),
                    _ => "Reading the git history.".to_owned(),
                })
            }
        };
        let current = self.facts.as_ref().is_some_and(|facts| {
            facts.agents == agents && facts.uncommitted == self.uncommitted && facts.records.is_ok() == records.is_ok()
        });
        if current && self.touches == found && before == self.records.as_ref().map(|(upto, _)| *upto) {
            return;
        }
        self.facts = Some(Facts {
            files: files(&town.atlas, &found, &sessions, |path| town.file_at(path)),
            agents,
            records,
            uncommitted: self.uncommitted.clone(),
            now: moment,
        });
        self.touches = found;
        self.sort();
    }

    /// Asks which files differ from the last commit. The answer always describes this moment, not the playhead's.
    fn read_uncommitted(&mut self, town: &Rc<Town>, cx: &mut Context<Self>) {
        let state = self.kit.state.read(cx);
        let by_path = |town: &Town, changes: Vec<(String, u32)>| -> HashMap<String, u32> {
            let place = |(path, lines): (String, u32)| {
                let file = town.atlas.files.get(town.file_at(&path)? as usize)?;
                Some((file.path.clone(), lines.max(1)))
            };
            changes.into_iter().filter_map(place).collect()
        };
        if let Some(seed) = &state.demo {
            let lines = |diff: &banyan_client::FileDiff| (diff.file.clone(), diff.additions + diff.deletions);
            self.uncommitted = Ok(by_path(town, seed.diffs.iter().map(lines).collect()));
            return;
        }
        let Some(api) = &state.api else {
            self.uncommitted = Err("The service is not connected.".into());
            return;
        };
        let (request, town) = (api.vcs_status(&state.directory), town.clone());
        self._task = Some(cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |this, cx| {
                this.uncommitted = match answer {
                    Ok(changed) => {
                        let lines = changed.into_iter().map(|file| (file.file, file.additions + file.deletions));
                        Ok(by_path(&town, lines.collect()))
                    }
                    Err(error) => Err(format!("Could not read the uncommitted changes: {error}")),
                };
                this.refresh(cx);
            })
            .ok();
        }));
    }

    /// Sorts the files by the two chosen measures.
    fn sort(&mut self) {
        let Some(facts) = &self.facts else { return };
        self.layers = [facts.layer(self.height), facts.layer(self.colour)];
        self.looks = match &self.layers {
            [Ok(height), Ok(colour)] => facts.looks((self.height, self.colour), (height, colour), LOOKS),
            _ => Vec::new(),
        };
        self.dirty = true;
    }

    fn choose(&mut self, height: Measure, colour: Measure, cx: &mut Context<Self>) {
        (self.height, self.colour, self.filter) = (height, colour, None);
        self.sort();
        cx.notify();
    }

    fn only(&mut self, axis: Axis, step: u8, cx: &mut Context<Self>) {
        self.filter = (self.filter != Some((axis, step))).then_some((axis, step));
        self.dirty = true;
        cx.notify();
    }

    fn select(&mut self, file: Option<u32>, cx: &mut Context<Self>) {
        (self.selected, self.hover, self.dirty) = (file, None, true);
        cx.notify();
    }

    fn step_of(&self, axis: Axis, file: u32) -> Option<(u8, &Step)> {
        let layer = self.layers[axis as usize].as_ref().ok()?;
        let ix = *layer.of.get(file as usize)?;
        Some((ix, layer.steps.get(ix as usize)?))
    }

    fn passes(&self, file: u32) -> bool {
        self.filter.is_none_or(|(axis, step)| self.step_of(axis, file).is_some_and(|(ix, _)| ix == step))
    }

    fn fit(&mut self) {
        let Some(town) = self.town.ready() else { return };
        let corners = town.graph.clusters.iter().flat_map(|cluster| {
            let (at, r) = (cluster.center, cluster.radius);
            [(-r, -r), (r, -r), (r, r), (-r, r)].map(|(x, y)| v3(at.x + x, 0.0, at.y + y))
        });
        self.eye.camera.fit(corners.collect::<Vec<_>>(), 34.0);
    }

    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.stale) {
            self.sync(cx);
        }
        let effects = Settings::get(cx).effects;
        let size = self.eye.size();
        let passed = self.eye.tick();
        let first = !self.fitted && self.eye.placed() && self.facts.is_some();
        if first {
            self.fit();
            self.fitted = true;
        }
        if self.eye.size() != size && !first {
            self.fit();
        }
        if !effects.three_d {
            self.eye.camera.yaw.target = YAW;
            self.eye.camera.pitch.target = PITCH;
        }
        let passed = if first || !effects.motion { 10.0 } else { passed };
        let mut moving = self.eye.camera.step(passed);

        let count = self.facts.as_ref().map_or(0, |facts| facts.files.len());
        self.rising.resize(count, 1.0);
        let targets: Vec<f32> = (0..count as u32)
            .map(|file| self.step_of(Axis::Height, file).map_or(1.0, |(_, step)| floors(step.level) as f32))
            .collect();
        let keep = (-passed * 9.0).exp();
        for (now, target) in self.rising.iter_mut().zip(targets) {
            if *now == target {
                continue;
            }
            let next = target + (*now - target) * keep;
            *now = if (next - target).abs() < 0.3 { target } else { next };
            moving = true;
        }
        if moving || std::mem::take(&mut self.dirty) || self.eye.size() != size {
            self.draw(Palette::of(cx));
        }
        if moving && effects.motion {
            window.request_animation_frame();
        }
    }

    fn draw(&mut self, p: Palette) {
        let Some(town) = self.town.ready().cloned() else { return };
        let (graph, camera) = (&town.graph, &self.eye.camera);
        let (zoom, size) = (camera.zoom.value, camera.viewport);
        let mut city = City::new(camera);
        let depth = |at: V2| camera.depth(v3(at.x, 0.0, at.y));
        let ground = |node: u32| {
            let at = graph.nodes[node as usize].at;
            v2(at.x, at.y)
        };
        let mut plates: Vec<_> =
            graph.clusters.iter().map(|plate| (v2(plate.center.x, plate.center.y), plate)).collect();
        plates.sort_by(|a, b| a.1.depth.cmp(&b.1.depth).then(depth(b.0).total_cmp(&depth(a.0))));
        for (middle, plate) in &plates {
            let color = mix(p.bg, p.muted, 0.1 + 0.05 * (plate.depth.min(2) as f32));
            city.plate(*middle, plate.radius, (plate.radius * 0.08).min(9.0 / zoom), color);
        }

        let corners = [v2(0.0, 0.0), v2(size.x, 0.0), v2(0.0, size.y), size].map(|corner| camera.ground(corner));
        let low = corners.iter().fold(v2(f32::MAX, f32::MAX), |low, at| v2(low.x.min(at.x), low.y.min(at.z)));
        let high = corners.iter().fold(v2(f32::MIN, f32::MIN), |high, at| v2(high.x.max(at.x), high.y.max(at.z)));
        // A large project is drawn from its most used files down, but what stands out is always there.
        let mut nodes = graph.detail(low, high, zoom.max(0.001), 3000).nodes;
        nodes.extend(
            self.looks.iter().map(|look| look.file as u32).chain(self.selected).map(|file| town.node[file as usize]),
        );
        nodes.sort_unstable();
        nodes.dedup();
        nodes.sort_by(|a, b| depth(ground(*b)).total_cmp(&depth(ground(*a))));

        self.spots.clear();
        for node in nodes {
            let file = town.file[node as usize];
            let (middle, half) = (ground(node), graph.nodes[node as usize].radius * SIDE * 0.5);
            let color = if self.passes(file) {
                self.step_of(Axis::Colour, file).map_or(mix(p.bg, p.muted, 0.3), |(_, step)| paint(p, step.tone))
            } else {
                mix(p.bg, p.muted, 0.2)
            };
            let tall = self.rising.get(file as usize).map_or(1, |floors| floors.round().max(1.0) as usize);
            if self.selected == Some(file) {
                city.outline(middle, half + 5.0 / zoom, 2.0, p.text);
            }
            city.tower(middle, half, 0.0, &vec![color; tall]);
            let roof = city.at(middle, half * 2.0 * tall as f32);
            self.spots.push(Spot { ix: file, foot: city.at(middle, 0.0), roof, half: half * zoom });
        }

        let mut room = Room::new(size);
        let mut names = Vec::new();
        let mut place = |at: V2, text: &str, strong: bool| {
            if room.claim(at, text) {
                names.push((at, SharedString::from(text.to_owned()), strong));
            }
        };
        let spots: HashMap<u32, &Spot> = self.spots.iter().map(|spot| (spot.ix, spot)).collect();
        let above = |file: u32| spots.get(&file).map(|spot| spot.roof - v2(0.0, spot.half * 0.7 + 10.0));
        let name = |file: u32| graph.nodes[town.node[file as usize] as usize].name.as_str();
        let looked = self.looks.iter().map(|look| look.file as u32).filter(|file| self.passes(*file));
        for file in self.selected.into_iter().chain(looked) {
            if let Some(at) = above(file) {
                place(at, name(file), true);
            }
        }
        let middle = size * 0.5;
        let near = camera.ground(middle + v2(0.0, 1.0)) - camera.ground(middle);
        let near = v2(near.x, near.z).normalized();
        for (middle, plate) in &plates {
            place(city.at(*middle + near * plate.radius, 0.0) + v2(0.0, 12.0), &plate.label, false);
        }
        for spot in self.spots.iter().filter(|spot| spot.half > 10.0 && self.passes(spot.ix)) {
            place(spot.roof - v2(0.0, spot.half * 0.7 + 10.0), name(spot.ix), false);
        }
        self.names = names;
        self.picture = Rc::new(city.shapes);
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.eye.moved(event, Settings::get(cx).effects.three_d) {
            (self.hover, self.dirty) = (None, true);
            return cx.notify();
        }
        let at = self.eye.local(event.position);
        let hover = pick(&self.spots, at).map(|file| (file, at));
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn picker(&self, axis: Axis, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (id, now) = match axis {
            Axis::Height => ("layers-height", self.height),
            Axis::Colour => ("layers-colour", self.colour),
        };
        let view = cx.entity();
        Button::new(id).small().outline().w_full().label(now.name()).dropdown_caret(true).dropdown_menu(
            move |mut menu, _, _| {
                for measure in Measure::ALL.into_iter().filter(|measure| axis == Axis::Colour || measure.ordered()) {
                    let view = view.clone();
                    let item = PopupMenuItem::new(measure.name()).checked(measure == now);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| match axis {
                            Axis::Height => this.choose(measure, this.colour, cx),
                            Axis::Colour => this.choose(this.height, measure, cx),
                        })
                    }));
                }
                menu
            },
        )
    }

    fn steps(&self, p: Palette, axis: Axis, cx: &mut Context<Self>) -> AnyElement {
        let layer = match &self.layers[axis as usize] {
            Ok(layer) => layer,
            Err(reason) => return div().text_xs().text_color(p.muted).child(reason.clone()).into_any_element(),
        };
        let rows = layer.steps.iter().enumerate().map(|(ix, step)| {
            let mark = match axis {
                Axis::Height => div().w(px(9.)).h(px(3. + 2.5 * f32::from(step.level))).bg(p.muted),
                Axis::Colour => div().size(px(10.)).rounded(px(2.)).bg(paint(p, step.tone)),
            };
            let on = self.filter == Some((axis, ix as u8));
            h_flex()
                .id(("layers-step", ix + axis as usize * 100))
                .px_1p5()
                .py_0p5()
                .gap_2()
                .rounded(px(5.))
                .cursor_pointer()
                .when(on, |row| row.bg(p.lifted).font_medium())
                .hover(|row| row.bg(p.lifted))
                .child(h_flex().h(px(14.)).w(px(10.)).flex_none().items_end().child(mark))
                .child(div().flex_1().min_w_0().truncate().child(step.label.clone()))
                .child(div().text_color(p.muted).child(step.count.to_string()))
                .on_click(cx.listener(move |this, _, _, cx| this.only(axis, ix as u8, cx)))
        });
        v_flex().text_xs().children(rows).into_any_element()
    }

    fn panel(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = |text: &'static str| div().text_xs().text_color(p.muted).child(text);
        let past = !self.kit.state.read(cx).is_live();
        let measured = [self.height, self.colour].contains(&Measure::Uncommitted);
        let looks = self.looks.iter().map(|look| {
            let file = look.file as u32;
            let path = self.path(file).unwrap_or_default();
            v_flex()
                .id(("layers-look", look.file))
                .px_1p5()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .when(self.selected == Some(file), |row| row.bg(p.lifted))
                .hover(|row| row.bg(p.lifted))
                .child(div().text_sm().font_medium().truncate().child(words::file_name(&path)))
                .child(div().text_xs().text_color(p.muted).child(look.reason.clone()))
                .on_click(cx.listener(move |this, _, _, cx| this.select(Some(file), cx)))
        });
        let unread = self.layers.iter().any(Result::is_err);
        div().flex_none().w(px(276.)).h_full().border_l_1().border_color(p.line).overflow_y_scrollbar().child(
            v_flex()
                .p_3()
                .gap_2()
                .child(title("Height shows"))
                .child(self.picker(Axis::Height, cx))
                .child(self.steps(p, Axis::Height, cx))
                .child(div().h(px(4.)))
                .child(title("Colour shows"))
                .child(self.picker(Axis::Colour, cx))
                .child(self.steps(p, Axis::Colour, cx))
                .children((past && measured).then(|| {
                    div().text_xs().text_color(p.muted).child("Uncommitted lines are read now, not at the playhead.")
                }))
                .child(div().h(px(1.)).my_1().bg(p.line))
                .child(div().px_1p5().text_sm().font_semibold().child("Worth a look"))
                .when(self.looks.is_empty(), |column| {
                    let text = if unread { "Needs both measures." } else { "No file stands out on both measures." };
                    column.child(div().px_1p5().text_xs().text_color(p.muted).child(text))
                })
                .child(v_flex().gap_0p5().children(looks)),
        )
    }

    fn path(&self, file: u32) -> Option<String> {
        self.facts.as_ref()?.files.get(file as usize).map(|file| file.path.clone())
    }

    /// Everything known about one file.
    fn about(&self, p: Palette, file: u32) -> Option<gpui_kit::Div> {
        let path = self.path(file)?;
        let rows = self.facts.as_ref()?.about(file as usize);
        Some(
            parts::card(p)
                .w(px(270.))
                .gap_1()
                .text_xs()
                .child(div().text_sm().font_semibold().truncate().child(words::file_name(&path)))
                .child(div().pb_1().text_color(p.muted).truncate().child(path))
                .children(rows.into_iter().map(|(name, value)| parts::fact(p, name, value))),
        )
    }

    fn chosen(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let file = self.selected?;
        let path = self.path(file)?;
        let ask = cx.listener(move |this, _, _, cx| this.kit.state.update(cx, |state, cx| state.ask(&path, cx)));
        let buttons = h_flex()
            .pt_1()
            .gap_1()
            .child(Button::new("layers-ask").small().label("Ask about this file").on_click(ask))
            .child(
                Button::new("layers-close")
                    .ghost()
                    .small()
                    .label("Close")
                    .on_click(cx.listener(|this, _, _, cx| this.select(None, cx))),
            );
        Some(self.about(p, file)?.absolute().left_3().bottom_3().child(buttons))
    }

    fn hovered(&self, p: Palette) -> Option<impl IntoElement + use<>> {
        let (file, at) = self.hover.filter(|(file, _)| Some(*file) != self.selected)?;
        let size = self.eye.size();
        let left = if at.x + 290.0 > size.x { at.x - 284.0 } else { at.x + 14.0 };
        let top = (at.y + 14.0).min(size.y - 262.0);
        Some(self.about(p, file)?.absolute().left(px(left.max(0.0))).top(px(top.max(0.0))))
    }

    fn questions(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let chips = QUESTIONS.map(|(text, height, colour)| {
            Button::new(text)
                .small()
                .outline()
                .label(text)
                .selected((height, colour) == (self.height, self.colour))
                .tooltip(format!("Height: {}. Colour: {}.", height.name().to_lowercase(), colour.name().to_lowercase()))
                .on_click(cx.listener(move |this, _, _, cx| this.choose(height, colour, cx)))
        });
        let shown = self.filter.map(|(axis, step)| {
            let count = self.layers[axis as usize].as_ref().ok().and_then(|layer| layer.steps.get(step as usize));
            let count = count.map_or(0, |step| step.count as u64);
            Button::new("layers-clear")
                .small()
                .ghost()
                .label(format!("Only {}. Show all", plural(count, "file")))
                .on_click(cx.listener(|this, _, _, cx| {
                    (this.filter, this.dirty) = (None, true);
                    cx.notify();
                }))
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_1p5()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(p.line)
            .children(chips)
            .children(shown)
    }
}

impl Render for Layers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.advance(window, cx);
        let p = Palette::of(cx);
        if let Some(message) = parts::town_message(p, &self.town, &self.kit.library) {
            return message;
        }
        let picture = self.picture.clone();
        let names = self.names.iter().map(|(at, text, strong)| {
            let wide = Room::width(text) + 24.0;
            h_flex()
                .absolute()
                .left(px(at.x - wide * 0.5))
                .top(px(at.y - 9.0))
                .w(px(wide))
                .justify_center()
                .text_xs()
                .whitespace_nowrap()
                .text_color(if *strong { p.text } else { p.muted })
                .when(*strong, |name| name.font_semibold())
                .child(text.clone())
        });
        let scene = div()
            .id("layers-scene")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, _| this.eye.down(event)))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.mouse_moved(event, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    let Some(at) = this.eye.up(event) else { return };
                    let file = pick(&this.spots, at);
                    if event.click_count == 2 && file.is_none() {
                        this.fit();
                    }
                    this.select(file, cx);
                }),
            )
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.eye.cancel()))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.eye.scroll(event);
                (this.hover, this.dirty) = (None, true);
                cx.notify();
            }))
            .child(self.eye.canvas(cx.entity(), move |origin, window, _| {
                let mut shapes = Shapes::new(origin, p);
                city::paint(&picture, &mut shapes);
                shapes.paint(window);
            }))
            .children(names)
            .children(self.chosen(p, cx))
            .children(self.hovered(p));
        v_flex()
            .size_full()
            .child(self.questions(p, cx))
            .child(h_flex().flex_1().min_h_0().items_stretch().child(scene).child(self.panel(p, cx)))
            .into_any_element()
    }
}

fn paint(p: Palette, tone: Tone) -> Hsla {
    match tone {
        Tone::Level(level) => mix(p.bg, p.sky, [0.2, 0.38, 0.58, 0.79, 1.0][level.min(4) as usize]),
        Tone::Name(ix) => [p.sky, p.amber, p.violet, p.leaf, p.coral, p.bark][ix as usize % 6],
        Tone::Good => p.leaf,
        Tone::Bad => p.coral,
        Tone::Fine => p.muted,
        Tone::Quiet => mix(p.bg, p.muted, 0.32),
    }
}
