//! The code base as a transit map: a line is a chain of files that use each other, agents are the trains.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use banyan_client::lab::atlas::Atlas;
use banyan_client::lab::metro::{self, Network, stem};
use banyan_client::lab::touches::touches;
use banyan_client::{Change, Id, ToolKind};
use banyan_scene::lab::metro::{GAP, Map, along};
use banyan_scene::math::{V2, v2, v3};
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent, SharedString,
    Subscription, Task, Window, div, px,
};

use super::eye::Eye;
use super::library::{Load, Town};
use super::{Kit, LabView, parts};
use crate::paint::{Shapes, lit, mix};
use crate::settings::Settings;
use crate::state::Signal;
use crate::theme::Palette;

pub const VIEW: LabView = LabView {
    id: "metro",
    name: "Metro map",
    about: "The project as a transit map. Each line is a real chain of files that use each other, from an entry point down, and working agents are the trains.",
    icon: "icons/train-front.svg",
    open: |kit, window, cx| cx.new(|cx| Metro::new(kit, window, cx)).into(),
};

/// Room the panel takes at the right edge, in pixels.
const PANEL: f32 = 284.0;
/// Seconds a train takes to its next stop.
const RIDE: f32 = 1.4;

struct Metro {
    kit: Kit,
    eye: Eye,
    town: Load<Town>,
    plan: Option<Rc<Plan>>,
    _task: Option<Task<()>>,
    /// The transcripts changed since the last frame.
    stale: bool,
    fitted: bool,
    trains: Vec<Train>,
    edited: HashSet<u32>,
    /// The file whose neighbours the panel lists.
    selected: Option<u32>,
    hover: Option<u32>,
    picture: Rc<Vec<Piece>>,
    names: Vec<Name>,
    _subscriptions: Vec<Subscription>,
}

struct Plan {
    network: Network,
    map: Map,
    /// Lines at each station.
    at: Vec<Vec<u32>>,
    uses: Vec<Vec<u32>>,
    used: Vec<Vec<u32>>,
}

/// An agent, standing at the file it last touched.
struct Train {
    id: Id,
    name: SharedString,
    slot: usize,
    file: Option<u32>,
    path: String,
    station: Option<u32>,
    way: Vec<V2>,
    went: f32,
}

enum Piece {
    Track(V2, V2, f32, Hsla),
    Train(V2, f32, Hsla),
}

struct Name {
    at: V2,
    text: SharedString,
    strong: bool,
}

/// A box on screen: its middle and half its size.
type Area = (V2, V2);

impl Metro {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&kit.library, |view, _, cx| view.load(cx)),
            cx.subscribe(&kit.state, |view, _, signal, cx| {
                let shown = match signal {
                    Signal::Store(change) => !matches!(change, Change::Inbox(_) | Change::Catalog),
                    Signal::Active | Signal::Playhead => true,
                    _ => false,
                };
                if shown {
                    view.stale = true;
                    cx.notify();
                }
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        let mut view = Self {
            kit,
            // Straight from above, so the ground is a sheet of paper.
            eye: Eye::new(0.0, std::f32::consts::FRAC_PI_2),
            town: Load::Idle,
            plan: None,
            _task: None,
            stale: true,
            fitted: false,
            trains: Vec::new(),
            edited: HashSet::new(),
            selected: None,
            hover: None,
            picture: Rc::default(),
            names: Vec::new(),
            _subscriptions: subscriptions,
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (town, demo) = self.kit.library.update(cx, |library, cx| (library.town(cx), library.is_demo(cx)));
        let same = match (town.ready(), self.town.ready()) {
            (Some(new), Some(old)) => Rc::ptr_eq(new, old),
            _ => false,
        };
        self.town = town;
        if same {
            return;
        }
        (self.plan, self.selected, self.hover) = (None, None, None);
        self.trains.clear();
        cx.notify();
        let Some(town) = self.town.ready() else { return };
        let atlas = Atlas { files: town.atlas.files.clone(), links: town.atlas.links.clone(), ..Default::default() };
        let work = cx.background_executor().spawn(async move {
            let atlas = if demo { metro::demo(&atlas) } else { atlas };
            let network = Network::new(&atlas);
            let lines: Vec<Vec<u32>> = network.lines.iter().map(|line| line.stops.clone()).collect();
            let (mut uses, mut used) = (vec![Vec::new(); atlas.files.len()], vec![Vec::new(); atlas.files.len()]);
            for link in &atlas.links {
                uses[link.from as usize].push(link.to);
                used[link.to as usize].push(link.from);
            }
            Plan { map: Map::new(network.stations.len(), &lines), at: network.lines_at(), network, uses, used }
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let plan = work.await;
            this.update(cx, |view, cx| {
                view.plan = Some(Rc::new(plan));
                (view.stale, view.fitted) = (true, false);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Finds where the agents are and which files they changed, at the moment on show.
    fn sync(&mut self, moves: bool, cx: &mut Context<Self>) {
        let (Some(town), Some(plan)) = (self.town.ready().cloned(), self.plan.clone()) else { return };
        let state = self.kit.state.read(cx);
        let family = state.family();
        let touched = touches(&state.store, &family, Some(state.moment()));
        self.edited = touched
            .iter()
            .filter(|touch| touch.kind == ToolKind::Edit)
            .filter_map(|touch| town.file_at(&touch.path))
            .collect();
        let known = std::mem::take(&mut self.trains);
        self.trains = family
            .iter()
            .enumerate()
            .filter_map(|(slot, id)| {
                let last = touched.iter().rev().find(|touch| touch.session == *id)?;
                let info = &state.store.session(id)?.info;
                let name = info.title.as_deref().or(info.agent.as_deref()).unwrap_or("Agent").to_owned();
                let file = town.file_at(&last.path);
                let station = file.and_then(|file| plan.network.station(file));
                let here = |station: u32| vec![plan.map.stations[station as usize]];
                let old = known.iter().find(|train| train.id == *id);
                let (way, went) = match (old, station) {
                    (Some(old), _) if old.station == station => (old.way.clone(), old.went),
                    (Some(old), Some(to)) if moves => {
                        let way = old.station.and_then(|from| plan.map.way(from, to));
                        way.map_or_else(|| (here(to), 1.0), |way| (way, 0.0))
                    }
                    (_, Some(to)) => (here(to), 1.0),
                    (_, None) => (Vec::new(), 1.0),
                };
                Some(Train { id: id.clone(), name: name.into(), slot, file, path: last.path.clone(), station, way, went })
            })
            .collect();
    }

    fn fit(&mut self) {
        let Some(plan) = &self.plan else { return };
        let camera = &mut self.eye.camera;
        let full = camera.viewport;
        camera.viewport.x = (full.x - PANEL).max(200.0);
        let size = plan.map.size;
        camera.fit([v3(-0.8, 0.0, -0.4), v3(size.x + 0.8, 0.0, size.y + 0.4)], 30.0);
        camera.viewport = full;
        camera.zoom.target = camera.zoom.target.min(90.0);
        camera.focus[0].target += PANEL * 0.5 / camera.zoom.target;
    }

    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let motion = Settings::get(cx).effects.motion;
        let passed = self.eye.tick();
        if !self.eye.placed() || self.plan.is_none() {
            return;
        }
        if std::mem::take(&mut self.stale) {
            self.sync(motion, cx);
        }
        let first = !std::mem::replace(&mut self.fitted, true);
        if first {
            self.fit();
        }
        let mut moving = self.eye.camera.step(if first || !motion { 10.0 } else { passed });
        for train in &mut self.trains {
            train.went = if motion { (train.went + passed / RIDE).min(1.0) } else { 1.0 };
            moving |= train.went < 1.0;
        }
        self.draw(Palette::of(cx));
        if moving && motion {
            window.request_animation_frame();
        }
    }

    fn on_screen(&self, at: V2) -> V2 {
        self.eye.camera.project(v3(at.x, 0.0, at.y))
    }

    fn draw(&mut self, p: Palette) {
        let Some(plan) = self.plan.clone() else { return };
        let zoom = self.eye.camera.zoom.value;
        let selected = self.selected.and_then(|file| plan.network.station(file));
        let mut picture = Vec::new();
        let mut tracks = Vec::new();
        let wide = (zoom * GAP * 0.86).clamp(1.5, 9.0);
        for (ix, track) in plan.map.tracks.iter().enumerate() {
            let through = selected.is_none_or(|stop| plan.at[stop as usize].contains(&(ix as u32)));
            let color = if through { line_color(&p, ix) } else { mix(line_color(&p, ix), p.bg, 0.7) };
            let points: Vec<V2> = track.iter().map(|at| self.on_screen(*at)).collect();
            for (step, pair) in points.windows(2).enumerate() {
                // Each piece reaches into the next, so no notch opens on the outside of a bend.
                let reach = (pair[1] - pair[0]).normalized() * (wide * 0.2);
                let tail = if step == 0 { v2(0.0, 0.0) } else { reach };
                picture.push(Piece::Track(pair[0] - tail, pair[1] + reach, wide, color));
                tracks.push((pair[0], pair[1]));
            }
        }

        // Trains at one station stand next to each other.
        let side = (zoom * 0.2).clamp(8.0, 13.0);
        let mut standing: HashMap<Option<u32>, usize> = HashMap::new();
        let mut blocks: Vec<(usize, V2)> = Vec::new();
        for (ix, train) in self.trains.iter().enumerate().filter(|(_, train)| !train.way.is_empty()) {
            let slot = standing.entry(train.station).or_default();
            let eased = banyan_scene::anim::ease_in_out(train.went);
            let foot = self.on_screen(along(&train.way, eased)) - v2(0.0, self.radius(train.station) + 1.0);
            let at = foot + v2(*slot as f32 * (side * 1.6), 0.0);
            *slot += 1;
            picture.push(Piece::Train(at, side, agent_color(p, train.slot)));
            blocks.push((ix, at));
        }
        self.names = self.place_names(&plan, &tracks, &blocks, side);
        self.picture = Rc::new(picture);
    }

    fn radius(&self, station: Option<u32>) -> f32 {
        let changes = |stop: u32| self.plan.as_ref().is_some_and(|plan| plan.at[stop as usize].len() > 1);
        let base = (self.eye.camera.zoom.value * 0.115).clamp(3.0, 7.0);
        if station.is_some_and(changes) { base * 1.55 } else { base }
    }

    /// Finds room for names: trains first, then what is asked about, then stations by weight.
    fn place_names(&self, plan: &Plan, tracks: &[(V2, V2)], blocks: &[(usize, V2)], side: f32) -> Vec<Name> {
        let Some(town) = self.town.ready() else { return Vec::new() };
        let size = self.eye.camera.viewport;
        let spots: Vec<V2> = plan.map.stations.iter().map(|at| self.on_screen(*at)).collect();
        let radii: Vec<f32> = (0..spots.len() as u32).map(|stop| self.radius(Some(stop))).collect();
        let mut taken: Vec<Area> =
            blocks.iter().map(|(_, at)| (*at - v2(0.0, side * 0.6), v2(side * 0.9, side * 0.9))).collect();
        let mut names = Vec::new();
        let mut put = |text: &str, strong: bool, options: &[V2], most: usize, own: Option<usize>| {
            let half = v2(width(text) * 0.5, 7.5);
            let clear = |middle: V2| {
                let inside = middle.x - half.x > 4.0
                    && middle.x + half.x < size.x - PANEL
                    && middle.y > 10.0
                    && middle.y < size.y - 10.0;
                let free = taken.iter().all(|area| !overlap((middle, half + v2(2.0, 0.0)), *area));
                let off_stops = spots.iter().zip(&radii).enumerate().all(|(stop, (at, radius))| {
                    Some(stop) == own || !overlap((middle, half), (*at, v2(*radius + 1.0, *radius + 1.0)))
                });
                inside && free && off_stops
            };
            let crossed = |middle: V2| tracks.iter().filter(|(a, b)| cuts(*a, *b, (middle, half))).count();
            let best = options.iter().filter(|at| clear(**at)).map(|at| (crossed(*at), *at)).min_by_key(|(cost, _)| *cost);
            if let Some((_, at)) = best.filter(|(cost, _)| *cost <= most) {
                taken.push((at, half));
                names.push(Name { at, text: text.to_owned().into(), strong });
            }
        };
        for (ix, at) in blocks {
            let text = short(&self.trains[*ix].name);
            let up = side * 1.9 + 8.0;
            let options: Vec<V2> = (0..4).map(|row| *at - v2(0.0, up + row as f32 * 16.0)).collect();
            put(&text, true, &options, usize::MAX, None);
        }
        let mut order: Vec<usize> = (0..spots.len()).collect();
        let near: HashSet<u32> = self.selected.map(|file| neighbours(plan, file)).unwrap_or_default();
        order.sort_by_key(|stop| {
            let file = plan.network.stations[*stop];
            let asked = self.hover == Some(file) || self.selected == Some(file);
            let ridden = self.trains.iter().any(|train| train.station == Some(*stop as u32));
            let ends = plan.network.lines.iter().any(|line| line.stops.first() == Some(&(*stop as u32)));
            let rank = [asked, ridden, near.contains(&file), plan.at[*stop].len() > 1, ends];
            let rank = rank.iter().position(|holds| *holds).unwrap_or(rank.len());
            (rank, std::cmp::Reverse(plan.used[file as usize].len()), *stop)
        });
        for stop in order {
            let file = plan.network.stations[stop];
            let Some(info) = town.atlas.files.get(file as usize) else { continue };
            let text = stem(info.path.rsplit('/').next().unwrap_or(&info.path));
            let asked = self.hover == Some(file) || self.selected == Some(file);
            let (at, half) = (spots[stop], width(text) * 0.5);
            let (x, y) = (half + radii[stop] + 5.0, radii[stop] + 10.0);
            let slant = v2(half + radii[stop] * 0.7 + 2.0, radii[stop] * 0.7 + 9.0);
            let options = [
                v2(0.0, y), v2(0.0, -y), v2(x, 0.0), v2(-x, 0.0),
                v2(slant.x, slant.y), v2(slant.x, -slant.y), v2(-slant.x, slant.y), v2(-slant.x, -slant.y),
            ]
            .map(|by| at + by);
            put(text, asked || plan.at[stop].len() > 1, &options, if asked { usize::MAX } else { 0 }, Some(stop));
        }
        names
    }

    fn select(&mut self, file: Option<u32>, cx: &mut Context<Self>) {
        self.selected = file;
        cx.notify();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>) {
        self.eye.down(event);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.eye.moved(event, false) {
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.eye.up(event).is_some() && self.hover.is_none() {
            self.select(None, cx);
        }
    }

    fn stations(&self, p: Palette, plan: &Rc<Plan>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let near: Option<HashSet<u32>> = self.selected.map(|file| neighbours(plan, file));
        let at = |stop: usize| self.on_screen(plan.map.stations[stop]);
        (0..plan.network.stations.len())
            .map(|stop| {
                let (at, file) = (at(stop), plan.network.stations[stop]);
                let (radius, changes) = (self.radius(Some(stop as u32)), plan.at[stop].len() > 1);
                let quiet = near.as_ref().is_some_and(|near| !near.contains(&file) && self.selected != Some(file));
                let ring = if self.selected == Some(file) || self.hover == Some(file) {
                    p.lime
                } else if quiet {
                    p.line_strong
                } else {
                    p.text
                };
                let edited = self.edited.contains(&file);
                // The part that takes the pointer is larger than the dot.
                let room = radius.max(8.0) + 2.0;
                div()
                    .id(("metro-stop", stop))
                    .absolute()
                    .left(px(at.x - room))
                    .top(px(at.y - room))
                    .size(px(room * 2.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(radius * 2.0))
                            .rounded_full()
                            .border_color(ring)
                            .map(|dot| if changes { dot.border(px(2.5)) } else { dot.border(px(1.5)) })
                            .bg(p.bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(edited, |dot| dot.bg(if quiet { p.line_strong } else { p.leaf })),
                    )
                    .on_hover(cx.listener(move |view, over: &bool, _, cx| {
                        if *over {
                            view.hover = Some(file);
                        } else if view.hover == Some(file) {
                            view.hover = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |view, _, _, cx| view.select(Some(file), cx)))
                    .into_any_element()
            })
            .collect()
    }

    fn panel(&self, p: Palette, plan: &Rc<Plan>, cx: &mut Context<Self>) -> AnyElement {
        let body = match self.selected {
            Some(file) => self.station_card(p, plan, file, cx),
            None => self.overview(p, plan, cx),
        };
        parts::card(p)
            .absolute()
            .top_3()
            .right_3()
            .w(px(PANEL - 24.0))
            .max_h(px((self.eye.size().y - 24.0).max(160.0)))
            .occlude()
            .child(div().id("metro-panel").flex_1().min_h_0().overflow_y_scrollbar().child(body))
            .into_any_element()
    }

    fn overview(&self, p: Palette, plan: &Rc<Plan>, cx: &mut Context<Self>) -> AnyElement {
        let files = self.town.ready().map_or(0, |town| town.atlas.files.len());
        let lines = plan.network.lines.iter().enumerate().map(|(ix, line)| {
            let first = plan.network.stations[line.stops[0] as usize];
            row(p, ("metro-line", ix))
                .child(div().w(px(14.)).h(px(4.)).flex_none().rounded(px(2.)).bg(line_color(&p, ix)))
                .child(div().flex_1().min_w_0().truncate().child(line.name.clone()))
                .child(div().flex_none().text_xs().text_color(p.muted).child(format!("{} stops", line.stops.len())))
                .on_click(cx.listener(move |view, _, _, cx| view.select(Some(first), cx)))
        });
        let (on, off): (Vec<&Train>, Vec<&Train>) = self.trains.iter().partition(|train| train.station.is_some());
        v_flex()
            .gap_2()
            .child(div().text_color(p.muted).child(format!(
                "{} of {files} files, on {} lines. Each stop uses the next one, and a line starts at a file no other uses.",
                plan.network.stations.len(),
                plan.network.lines.len(),
            )))
            .child(v_flex().children(lines))
            .children((!on.is_empty()).then(|| self.train_list(p, "Trains", &on, cx)))
            .children((!off.is_empty()).then(|| self.train_list(p, "Off the map", &off, cx)))
            .into_any_element()
    }

    fn train_list(&self, p: Palette, title: &'static str, trains: &[&Train], cx: &mut Context<Self>) -> AnyElement {
        let rows = trains.iter().map(|train| {
            let id = train.id.clone();
            let file = train.path.rsplit(['/', '\\']).next().unwrap_or(&train.path).to_owned();
            row(p, SharedString::from(format!("metro-train-{id}")))
                .items_start()
                .child(div().mt(px(5.)).size(px(9.)).flex_none().rounded(px(2.)).bg(agent_color(p, train.slot)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(train.name.clone()))
                        .child(div().text_xs().text_color(p.muted).truncate().child(file)),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.kit.state.update(cx, |state, cx| state.focus_on(Some(id.clone()), cx));
                }))
        });
        v_flex()
            .pt_1()
            .child(div().text_xs().font_semibold().text_color(p.muted).child(title))
            .children(rows)
            .into_any_element()
    }

    fn station_card(&self, p: Palette, plan: &Rc<Plan>, file: u32, cx: &mut Context<Self>) -> AnyElement {
        let Some(town) = self.town.ready() else { return div().into_any_element() };
        let path = town.atlas.files.get(file as usize).map(|file| file.path.clone()).unwrap_or_default();
        let lines = plan.network.station(file).map(|stop| plan.at[stop as usize].clone()).unwrap_or_default();
        let list = |title: &'static str, key: &'static str, files: &[u32]| {
            let mut files = files.to_vec();
            files.sort_by_key(|file| (plan.network.station(*file).is_none(), *file));
            let more = files.len().saturating_sub(8);
            let rows = files.into_iter().take(8).map(|other| {
                let path = town.atlas.files.get(other as usize).map_or("", |file| file.path.as_str());
                let name = path.rsplit('/').next().unwrap_or(path).to_owned();
                let on = plan.network.station(other).is_some();
                row(p, (key, other as usize))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(!on, |row| {
                        row.child(div().flex_none().text_xs().text_color(p.muted).child("off the map"))
                    })
                    .on_click(cx.listener(move |view, _, _, cx| view.select(Some(other), cx)))
                    .into_any_element()
            });
            let rows: Vec<AnyElement> = rows.collect();
            v_flex()
                .pt_1()
                .child(div().text_xs().font_semibold().text_color(p.muted).child(title))
                .when(rows.is_empty(), |list| list.child(div().py_1().text_color(p.muted).child("No file")))
                .children(rows)
                .when(more > 0, |list| {
                    list.child(div().text_xs().text_color(p.muted).child(format!("and {more} more")))
                })
        };
        let uses = list("Uses", "metro-uses", &plan.uses[file as usize]);
        let used = list("Used by", "metro-used", &plan.used[file as usize]);
        let asked = path.clone();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_base()
                            .font_semibold()
                            .child(path.rsplit('/').next().unwrap_or(&path).to_owned()),
                    )
                    .child(
                        Button::new("metro-close")
                            .xsmall()
                            .label("All lines")
                            .on_click(cx.listener(|view, _, _, cx| view.select(None, cx))),
                    ),
            )
            .child(div().text_xs().text_color(p.muted).truncate().child(path))
            .when(self.edited.contains(&file), |card| card.child("Changed in this session."))
            .children(lines.into_iter().map(|line| {
                let name = plan.network.lines.get(line as usize).map(|line| line.name.clone()).unwrap_or_default();
                parts::legend(p, line_color(&p, line as usize), format!("{name} line"))
            }))
            .child(uses)
            .child(used)
            .child(Button::new("metro-ask").small().label("Ask about this file").on_click(cx.listener(
                move |view, _, _, cx| view.kit.state.update(cx, |state, cx| state.ask(&asked, cx)),
            )))
            .into_any_element()
    }

    fn key(&self, p: Palette) -> impl IntoElement + use<> {
        let mark = |wide: f32, ring: f32, fill: Hsla, text: &'static str| {
            let dot = div().size(px(wide)).rounded_full().border(px(ring)).border_color(p.text).bg(fill);
            h_flex()
                .gap_2()
                .child(div().w(px(14.)).flex().justify_center().child(dot))
                .child(div().text_xs().text_color(p.muted).child(text))
        };
        parts::card(p)
            .absolute()
            .left_3()
            .bottom_3()
            .py_2()
            .gap_1()
            .child(mark(9.0, 1.5, p.bg, "File"))
            .child(mark(13.0, 2.5, p.bg, "File on several lines"))
            .child(mark(9.0, 1.5, p.leaf, "Changed in this session"))
    }
}

impl Render for Metro {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.step(window, cx);
        let waiting = parts::town_message(p, &self.town, &self.kit.library).or_else(|| match &self.plan {
            None => Some(parts::message(p, "Laying the track.").into_any_element()),
            Some(plan) if plan.network.lines.is_empty() => {
                let text = "The files of this project hardly use each other, so there is no line to draw.";
                Some(parts::message(p, text).into_any_element())
            }
            _ => None,
        });
        let plan = self.plan.clone().filter(|_| waiting.is_none());
        let Some(plan) = plan else { return div().size_full().children(waiting).into_any_element() };
        let picture = self.picture.clone();
        let track = picture.clone();
        let tracks = self.eye.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            for piece in track.iter() {
                if let Piece::Track(from, to, width, color) = piece {
                    shapes.line(*from, *to, *width, *color);
                }
            }
            shapes.paint(window);
        });
        let trains = self.eye.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            for piece in picture.iter() {
                if let Piece::Train(foot, side, color) = piece {
                    block(&mut shapes, *foot, *side, *color);
                }
            }
            shapes.paint(window);
        });
        let names = self.names.iter().map(|name| {
            let wide = width(&name.text) + 24.0;
            div()
                .absolute()
                .left(px(name.at.x - wide * 0.5))
                .top(px(name.at.y - 9.0))
                .w(px(wide))
                .text_center()
                .text_xs()
                .whitespace_nowrap()
                .text_color(if name.strong { p.text } else { p.muted })
                .when(name.strong, |text| text.font_semibold())
                .child(name.text.clone())
        });
        let names: Vec<_> = names.collect();
        div()
            .id("metro")
            .relative()
            .size_full()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|view, _, _, _| view.eye.cancel()))
            .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| {
                view.eye.scroll(event);
                cx.notify();
            }))
            .child(tracks)
            .children(self.stations(p, &plan, cx))
            .child(trains)
            .children(names)
            .child(self.key(p))
            .child(
                Button::new("metro-fit")
                    .absolute()
                    .left_3()
                    .top_3()
                    .small()
                    .icon(Icon::empty().path("icons/maximize.svg"))
                    .tooltip("Fit the whole map")
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.fit();
                        cx.notify();
                    })),
            )
            .child(self.panel(p, &plan, cx))
            .into_any_element()
    }
}

fn row(p: Palette, id: impl Into<gpui_kit::ElementId>) -> gpui_kit::Stateful<gpui_kit::Div> {
    h_flex().id(id).mx(px(-6.)).px(px(6.)).py_1().gap_2().rounded(px(6.)).cursor_pointer().hover(|row| row.bg(p.lifted))
}

/// A cube standing on `foot`, seen a little from the right and from above.
fn block(shapes: &mut Shapes, foot: V2, side: f32, color: Hsla) {
    let (half, back) = (side * 0.5, v2(side * 0.32, -side * 0.32));
    let front = [v2(-half, -side), v2(half, -side), v2(half, 0.0), v2(-half, 0.0)].map(|by| foot + by);
    shapes.face([front[0], front[1], front[1] + back, front[0] + back], lit(color, 1.14));
    shapes.face([front[1], front[2], front[2] + back, front[1] + back], lit(color, 0.7));
    shapes.face(front, lit(color, 0.9));
}

fn neighbours(plan: &Plan, file: u32) -> HashSet<u32> {
    plan.uses[file as usize].iter().chain(&plan.used[file as usize]).copied().collect()
}

fn overlap(a: Area, b: Area) -> bool {
    (a.0.x - b.0.x).abs() < a.1.x + b.1.x && (a.0.y - b.0.y).abs() < a.1.y + b.1.y
}

/// Whether a piece of track runs through a box.
fn cuts(from: V2, to: V2, (middle, half): Area) -> bool {
    let (mut enter, mut leave) = (0.0f32, 1.0f32);
    let by = to - from;
    for (start, step, low, high) in [
        (from.x, by.x, middle.x - half.x, middle.x + half.x),
        (from.y, by.y, middle.y - half.y, middle.y + half.y),
    ] {
        if step.abs() < 0.001 {
            if start < low || start > high {
                return false;
            }
            continue;
        }
        let (a, b) = ((low - start) / step, (high - start) / step);
        (enter, leave) = (enter.max(a.min(b)), leave.min(a.max(b)));
    }
    enter <= leave
}

fn line_color(p: &Palette, line: usize) -> Hsla {
    let colors = [p.lime, p.coral, p.leaf, p.amber, p.violet, p.accent, p.bark, p.faint];
    colors[line % colors.len()]
}

/// The colour an agent has on the code map.
fn agent_color(p: Palette, slot: usize) -> Hsla {
    [p.lime, p.sky, p.violet, p.amber, p.leaf, p.coral, p.accent, p.moss][slot % 8]
}

fn short(name: &str) -> String {
    const LONGEST: usize = 24;
    if name.chars().count() <= LONGEST {
        return name.to_owned();
    }
    let kept: String = name.chars().take(LONGEST - 1).collect();
    format!("{}…", kept.trim_end())
}

/// About how wide a name is on screen, in pixels.
fn width(text: &str) -> f32 {
    text.chars().count() as f32 * 6.7
}
