//! Street walk: the code city seen from the ground, a few steps behind the agent you follow.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use banyan_client::lab::walk as trips;
use banyan_client::{Change, Id, Millis, ToolKind, ToolPart, ToolState};
use banyan_scene::anim::ease_in_out;
use banyan_scene::lab::walk::{Block, Lens, Route, Side, Streets, TALL, figure, turn};
use banyan_scene::math::{Rng, V2, V3, v2, v3};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, FocusHandle, Hsla, KeyDownEvent, KeyUpEvent, MouseButton, SharedString, Subscription, Task, Window, div,
    px,
};

use super::eye::Eye;
use super::library::Town;
use super::{Kit, LabView, parts};
use crate::paint::{Shapes, lit, mix};
use crate::settings::Settings;
use crate::state::{Signal, now};
use crate::theme::Palette;
use crate::words;

pub const VIEW: LabView = LabView {
    id: "walk",
    name: "Street walk",
    about: "Walk through the code city behind an agent, from file to file in the order it read and changed them. \
            Good for retracing how it got to a change.",
    icon: "icons/footprints.svg",
    open: |kit, window, cx| cx.new(|cx| Walk::new(kit, window, cx)).into(),
};

/// The same block sizes and floors as on the code map.
const SIDE: f32 = 0.58;
/// Where the haze has swallowed everything.
const FAR: f32 = 6.0;
const SIGNS: f32 = 2.4;
/// How far the eye hangs back, and how high it is with that much room.
const BACK: f32 = 0.5;
const HIGH: f32 = 0.15;
const EYES: f32 = 0.12;
const PACE: f32 = 0.62;
const DWELL: Duration = Duration::from_millis(1600);
const STRIDE: f32 = 0.045;
const PLAN: f32 = 156.0;

struct Traveller {
    id: Id,
    name: SharedString,
    stops: Vec<Stop>,
    /// Files it touched that the code map does not know.
    unknown: usize,
}

struct Stop {
    path: String,
    file: u32,
    kind: ToolKind,
    at: Millis,
    said: SharedString,
    between: u32,
    failed: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Stays with the newest stop.
    Live,
    /// Walks the path to its end.
    Play,
    Still,
}

/// From which file, if any, to which.
type Leg = (Option<u32>, u32);

struct Sign {
    at: V2,
    text: SharedString,
    size: f32,
    mark: Option<Hsla>,
    folder: bool,
}

pub struct Walk {
    kit: Kit,
    focus: FocusHandle,
    /// Used for its size and for how far the user looks to the side.
    look: Eye,
    town: Option<Rc<Town>>,
    streets: Arc<Streets>,
    agents: Vec<Traveller>,
    followed: Option<Id>,
    mode: Mode,
    stop: usize,
    /// Whether to walk to `stop` or be there at once, until its way is known.
    wanted: Option<bool>,
    ways: HashMap<Leg, Rc<Route>>,
    way: Option<(Leg, Rc<Route>)>,
    /// Share of the way walked.
    walked: f32,
    /// The eye around the agent: the angle it hangs at and how far away.
    angle: f32,
    back: f32,
    settled: bool,
    /// The user walks on their own: where, and facing which way.
    own: Option<(V2, f32)>,
    held: HashSet<&'static str>,
    stale: bool,
    picture: Rc<Vec<(Vec<V2>, Hsla)>>,
    plan: Rc<Vec<(V2, f32, Hsla)>>,
    signs: Vec<Sign>,
    lens: Option<Lens>,
    district: Option<SharedString>,
    hover: Option<(u32, V2)>,
    example: Option<Vec<ToolPart>>,
    _search: Option<Task<()>>,
    _dwell: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Walk {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let subscriptions = vec![
            cx.subscribe(&kit.state, |walk, _, signal, cx| match signal {
                Signal::Store(Change::Inbox(_) | Change::Catalog) => {}
                Signal::Store(_) | Signal::Active | Signal::Playhead => {
                    walk.stale = true;
                    cx.notify();
                }
                Signal::Focus => {
                    let shown = walk.kit.state.read(cx).shown().cloned();
                    if let Some(id) = shown.filter(|id| walk.agents.iter().any(|agent| agent.id == *id)) {
                        walk.follow(id, cx);
                    }
                }
                _ => {}
            }),
            cx.observe(&kit.library, |_, _, cx| cx.notify()),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        let mut look = Eye::new(0.0, 0.0);
        look.tilt = (-0.5, 0.45);
        let example = kit.library.read(cx).is_demo(cx).then(|| trips::demo(now()));
        Self {
            kit,
            focus,
            look,
            town: None,
            streets: Arc::default(),
            agents: Vec::new(),
            followed: None,
            mode: Mode::Live,
            stop: 0,
            wanted: None,
            ways: HashMap::new(),
            way: None,
            walked: 1.0,
            angle: 0.0,
            back: BACK,
            settled: false,
            own: None,
            held: HashSet::new(),
            stale: true,
            picture: Rc::default(),
            plan: Rc::default(),
            signs: Vec::new(),
            lens: None,
            district: None,
            hover: None,
            example,
            _search: None,
            _dwell: None,
            _subscriptions: subscriptions,
        }
    }

    fn settle_in(&mut self, town: Rc<Town>) {
        let most = town.graph.nodes.iter().map(|node| node.degree_in).max().unwrap_or(0);
        let blocks = town.node.iter().map(|node| {
            let node = &town.graph.nodes[*node as usize];
            let half = node.radius * SIDE;
            let high = floors(node.degree_in, most) as f32 * half * 2.0;
            Block { middle: v2(node.at.x, node.at.y), half: v2(half, half), low: 0.0, high }
        });
        self.streets = Arc::new(Streets::new(blocks.collect()));
        (self.town, self.way, self.stale) = (Some(town), None, true);
        self.ways.clear();
    }

    /// Reads again which files the agents touched.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(town) = self.town.clone() else { return };
        let state = self.kit.state.read(cx);
        let moment = state.playhead;
        let traveller = |id: Id, name: SharedString, stops: Vec<trips::Stop>| {
            let all = stops.len();
            let stops: Vec<Stop> = stops
                .into_iter()
                .filter_map(|stop| {
                    let file = town.file_at(stop.path)?;
                    let (verb, _) =
                        words::describe(&stop.tool.name, stop.tool.state.input(), stop.tool.state.is_live());
                    Some(Stop {
                        path: town.atlas.files[file as usize].path.clone(),
                        file,
                        kind: stop.kind,
                        at: stop.at,
                        said: format!("{verb} {}", words::file_name(stop.path)).into(),
                        between: stop.between,
                        failed: matches!(stop.tool.state, ToolState::Error { .. }),
                    })
                })
                .collect();
            Traveller { id, name, unknown: all - stops.len(), stops }
        };
        let mut agents: Vec<Traveller> = state
            .family()
            .into_iter()
            .filter_map(|id| {
                let info = &state.store.session(&id)?.info;
                let name = info.title.clone().or_else(|| info.agent.clone()).unwrap_or_else(|| "Agent".into());
                let stops = trips::stops(&state.store, &id, moment);
                Some(traveller(id, name.into(), stops))
            })
            .collect();
        if let Some(tools) = &self.example {
            agents.push(traveller("example".into(), "Longer example walk".into(), trips::walked(tools, moment)));
        }
        agents.retain(|agent| !agent.stops.is_empty());
        self.agents = agents;
        let known = |id: &Id| self.agents.iter().any(|agent| agent.id == *id);
        if self.followed.as_ref().is_none_or(|id| !known(id)) {
            let shown = state.focus.clone().filter(known);
            let longest = self.agents.iter().max_by_key(|agent| agent.stops.len()).map(|agent| agent.id.clone());
            self.followed = shown.or(longest);
            (self.mode, self.stop, self.way) = (Mode::Live, usize::MAX, None);
        }
        let count = self.stops().len();
        if self.stop >= count {
            self.go(count.saturating_sub(1), false, cx);
        } else if self.mode == Mode::Live && self.stop + 1 < count && self.walked >= 1.0 {
            self.catch_up(cx);
        }
    }

    fn traveller(&self) -> Option<&Traveller> {
        self.agents.iter().find(|agent| Some(&agent.id) == self.followed.as_ref())
    }

    fn stops(&self) -> &[Stop] {
        self.traveller().map_or(&[], |agent| &agent.stops)
    }

    /// The way that leads to a stop. Several steps at one file share it.
    fn leg(&self, stop: usize) -> Option<Leg> {
        let stops = self.stops();
        let file = stops.get(stop)?.file;
        Some((stops[..stop].iter().rev().map(|stop| stop.file).find(|other| *other != file), file))
    }

    fn follow(&mut self, id: Id, cx: &mut Context<Self>) {
        (self.followed, self.mode, self.way, self.own) = (Some(id), Mode::Live, None, None);
        self.go(self.stops().len().saturating_sub(1), false, cx);
    }

    /// Goes to a stop, on foot or at once.
    fn go(&mut self, stop: usize, walk: bool, cx: &mut Context<Self>) {
        (self.stop, self.wanted, self._dwell) = (stop, Some(walk), None);
        cx.notify();
        let Some(leg) = self.leg(stop) else { return };
        if self.ways.contains_key(&leg) {
            return self.arrive(leg, cx);
        }
        let streets = self.streets.clone();
        self._search = Some(cx.spawn(async move |this, cx| {
            let route = cx.background_executor().spawn(async move { way(&streets, leg) }).await;
            this.update(cx, |walk, cx| {
                walk.ways.insert(leg, Rc::new(route));
                walk.arrive(leg, cx);
            })
            .ok();
        }));
    }

    /// The way is known: set out on it.
    fn arrive(&mut self, leg: Leg, cx: &mut Context<Self>) {
        let (Some(walk), Some(route)) = (self.wanted.take(), self.ways.get(&leg).cloned()) else { return };
        let there = self.way.as_ref().is_some_and(|(known, _)| *known == leg) && self.walked >= 1.0;
        let walk = walk && !there && Settings::get(cx).effects.motion;
        if !there {
            (self.walked, self.settled) = (if walk { 0.0 } else { 1.0 }, walk && self.way.is_some());
            self.way = Some((leg, route));
        }
        if !walk {
            self.pause(cx);
        }
        cx.notify();
    }

    /// Someone reached a stop: wait a little, then go on if there is more.
    fn pause(&mut self, cx: &mut Context<Self>) {
        if self.mode == Mode::Still {
            return;
        }
        self._dwell = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DWELL).await;
            this.update(cx, |walk, cx| match walk.mode {
                Mode::Play if walk.stop + 1 < walk.stops().len() => walk.go(walk.stop + 1, true, cx),
                Mode::Play => {
                    walk.mode = Mode::Still;
                    cx.notify();
                }
                Mode::Live if walk.stop + 1 < walk.stops().len() => walk.catch_up(cx),
                _ => {}
            })
            .ok();
        }));
    }

    /// Walks to the newest stop, skipping most of the way when it is far behind.
    fn catch_up(&mut self, cx: &mut Context<Self>) {
        let last = self.stops().len().saturating_sub(1);
        self.go(if last - self.stop > 3 { last } else { self.stop + 1 }, true, cx);
    }

    fn step_by(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.stops().len().saturating_sub(1);
        let next = self.stop.saturating_add_signed(by).min(last);
        (self.mode, self.own) = (Mode::Still, None);
        self.go(next, by > 0, cx);
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        self.own = None;
        if self.mode == Mode::Play {
            (self.mode, self._dwell) = (Mode::Still, None);
            return cx.notify();
        }
        self.mode = Mode::Play;
        let from = if self.stop + 1 >= self.stops().len() { 0 } else { self.stop };
        self.go(from, false, cx);
    }

    fn live(&mut self, cx: &mut Context<Self>) {
        (self.mode, self.own) = (Mode::Live, None);
        self.go(self.stops().len().saturating_sub(1), false, cx);
    }

    /// Back behind the agent, looking ahead.
    fn return_to(&mut self, cx: &mut Context<Self>) {
        (self.own, self.settled) = (None, false);
        self.held.clear();
        self.look.camera.yaw.snap(0.0);
        self.look.camera.pitch.snap(0.0);
        cx.notify();
    }

    /// Where the followed agent stands and which way it faces.
    fn agent_at(&self) -> Option<(V2, V2)> {
        let (leg, route) = self.way.as_ref()?;
        let far = route.length() * ease_in_out(self.walked);
        let at = route.at(far);
        let door = (self.streets.blocks.get(leg.1 as usize)?.middle - at).normalized();
        let turned = ((self.walked - 0.85) / 0.15).clamp(0.0, 1.0);
        Some((at, route.heading(far).lerp(door, turned).normalized()))
    }

    /// Moves everything on by one frame. True while something still moves.
    fn advance(&mut self, dt: f32, focused: bool, cx: &mut Context<Self>) -> bool {
        let mut moving = false;
        if self.walked < 1.0
            && let Some((_, route)) = &self.way
        {
            self.walked = (self.walked + dt / (route.length() / PACE).clamp(1.0, 7.0)).min(1.0);
            moving = true;
            if self.walked >= 1.0 {
                self.pause(cx);
            }
        }
        if let Some((at, ahead)) = self.agent_at() {
            let behind = |off: f32| ahead.x.atan2(ahead.y) + std::f32::consts::PI + off;
            let out = |angle: f32| v2(angle.sin(), angle.cos());
            let room = |angle: f32| self.streets.room(at, out(angle), BACK);
            // At a stop there is time to look for the side with the best view.
            let sides: &[f32] = if self.walked < 1.0 { &[0.0] } else { &[0.0, 0.35, -0.35, 0.7, -0.7, 1.0, -1.0] };
            let score = |off: f32| room(behind(off)) - off.abs() * 0.12;
            let off = sides.iter().copied().fold(0.0, |best, off| if score(off) > score(best) { off } else { best });
            let gap = turn(behind(off) - self.angle);
            let ease = if self.settled { 1.0 - (-dt * 4.5).exp() } else { 1.0 };
            self.angle = turn(self.angle + gap * ease);
            let most = room(self.angle).max(0.04);
            // A wall behind pushes the eye in at once, but it falls back gently.
            self.back = if self.settled { most.min(self.back + (most - self.back).max(0.0) * ease) } else { most };
            moving |= self.settled && (gap.abs() > 0.004 || most - self.back > 0.002);
            self.settled = true;
        }
        if !focused {
            self.held.clear();
        }
        if !self.held.is_empty() && self.own.is_some() {
            self.stride(dt * 0.55, dt * 1.7);
            moving = true;
        }
        moving
    }

    /// Moves the user as the held keys say.
    fn stride(&mut self, by: f32, spin: f32) {
        let Some((at, yaw)) = self.own else { return };
        let down = |keys: [&str; 2]| if keys.iter().any(|key| self.held.contains(key)) { 1.0 } else { 0.0 };
        let yaw = yaw + spin * (down(["right", ""]) - down(["left", ""]));
        let facing = yaw + self.look.camera.yaw.value;
        let ahead = v2(facing.sin(), facing.cos());
        let right = v2(facing.cos(), -facing.sin());
        let step = ahead * (down(["w", "up"]) - down(["s", "down"])) + right * (down(["d", ""]) - down(["a", ""]));
        self.own = Some((self.streets.slide(at, step.normalized() * by, 0.035), yaw));
    }

    fn lens(&self) -> Option<Lens> {
        let (turned, tilt) = (self.look.camera.yaw.value, self.look.camera.pitch.value);
        if let Some((at, yaw)) = self.own {
            return Some(Lens::new(v3(at.x, EYES, at.y), yaw + turned, tilt, self.look.size()));
        }
        let (at, _) = self.agent_at()?;
        let eye = at + v2(self.angle.sin(), self.angle.cos()) * self.back;
        let high = HIGH + (BACK - self.back) * 0.3;
        // Looks at the head of the agent, and a little up at the houses.
        let pitch = ((TALL - high) / self.back.max(0.1)).atan() + 0.05;
        let yaw = self.angle + std::f32::consts::PI + turned;
        Some(Lens::new(v3(eye.x, high, eye.y), yaw, pitch + tilt, self.look.size()))
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if keys.modifiers.control || keys.modifiers.platform || keys.modifiers.alt {
            return;
        }
        let known = ["w", "a", "s", "d", "up", "down", "left", "right"];
        match keys.key.as_str() {
            "escape" => self.return_to(cx),
            "space" => self.play(cx),
            key => {
                let Some(key) = known.into_iter().find(|known| *known == key) else { return };
                if self.own.is_none() {
                    let Some(lens) = self.lens() else { return };
                    self.own = Some((v2(lens.eye.x, lens.eye.z), lens.yaw));
                    self.look.camera.yaw.snap(0.0);
                    self.look.camera.pitch.snap(0.0);
                    (self.mode, self._dwell) = (Mode::Still, None);
                }
                // The first step is there at once, so a short press does something too.
                if self.held.insert(key) || !Settings::get(cx).effects.motion {
                    self.stride(0.05, 0.12);
                }
                if !Settings::get(cx).effects.motion {
                    self.held.clear();
                }
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.held.retain(|key| *key != event.keystroke.key);
        cx.notify();
    }

    /// The file whose building shows at a place on screen.
    fn building(&self, at: V2) -> Option<u32> {
        let lens = self.lens.as_ref()?;
        let along = lens.ray(at).normalized();
        let hits = self.streets.blocks.iter().enumerate();
        let hits = hits.filter_map(|(ix, block)| Some((block.hit(lens.eye, along)?, ix as u32)));
        hits.filter(|hit| hit.0 < FAR * 0.8).min_by(|a, b| a.0.total_cmp(&b.0)).map(|hit| hit.1)
    }

    /// Works out what this frame looks like.
    fn draw(&mut self, p: Palette) {
        let (Some(town), Some(lens)) = (self.town.clone(), self.lens()) else { return };
        let mut faces: Vec<(Vec<V2>, Hsla)> = Vec::new();
        let from = v2(lens.eye.x, lens.eye.z);
        let ground = mix(p.bg, p.line_strong, 0.32);
        let haze = |color: Hsla, far: f32| mix(color, p.bg, ((far - 0.6) / (FAR - 0.6)).clamp(0.0, 1.0));
        let size = self.look.size();
        let horizon = lens.horizon().clamp(0.0, size.y);
        faces.push((vec![v2(0.0, horizon), v2(size.x, horizon), size, v2(0.0, size.y)], ground));

        let near = |middle: V2, radius: f32| (middle.distance(from) - radius).max(0.0);
        let mut plates: Vec<_> = town.graph.clusters.iter().collect();
        plates.sort_by_key(|plate| plate.depth);
        self.district = None;
        for plate in plates {
            let middle = v2(plate.center.x, plate.center.y);
            let far = near(middle, plate.radius);
            if far == 0.0 {
                self.district = Some(if plate.path.is_empty() { "/".into() } else { plate.path.clone().into() });
            }
            if far > FAR {
                continue;
            }
            let color = haze(mix(p.bg, group_color(&p, &plate.path), 0.3), far * 0.7);
            for (at, half) in rows(middle, plate.radius) {
                let corner = |x: f32, y: f32| v3(at.x + half.x * x, 0.0, at.y + half.y * y);
                let flat = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
                faces.push((lens.face(&flat), color));
            }
        }

        let agent = self.agent_at();
        let color = p.lime;
        self.footprints(&lens, mix(color, ground, 0.25), &mut faces);

        let marks = self.marks(&p);
        let mut blocks = self.streets.blocks.clone();
        let files = blocks.len();
        let mut figures = Vec::new();
        for other in self.agents.iter().filter(|other| Some(&other.id) != self.followed.as_ref()) {
            let Some(last) = other.stops.last() else { continue };
            let door = self.streets.door(last.file as usize);
            let facing = (blocks[last.file as usize].middle - door).normalized();
            let at = self.streets.slide(door, facing.perp() * 0.07, 0.02);
            figures.push((at, facing, 0.0, p.moss, other.name.clone()));
        }
        if let Some((at, ahead)) = agent {
            let route = self.way.as_ref().map_or(0.0, |(_, route)| route.length());
            let step = if self.walked < 1.0 { (route * ease_in_out(self.walked) / STRIDE * 3.1).sin() } else { 0.0 };
            let name = self.traveller().map(|agent| agent.name.clone()).unwrap_or_default();
            figures.push((at, ahead, step, color, name));
        }
        for (at, ahead, step, ..) in &figures {
            blocks.extend(figure(*at, *ahead, *step));
        }
        for ix in lens.order(&blocks, FAR) {
            let block = blocks[ix];
            let far = block.distance(from);
            let shade = |side: Side, color: Hsla| {
                let light = match side {
                    Side::Top => 1.12,
                    Side::X => 0.94,
                    Side::Y => 0.8,
                    Side::Bottom => 0.7,
                };
                haze(lit(color, light), far)
            };
            if ix >= files {
                let (part, color) = ((ix - files) % 6, figures[(ix - files) / 6].3);
                let color = if part == 5 { mix(color, p.text, 0.45) } else { color };
                lens.sides(&block, |side, shape| faces.push((shape, shade(side, color))));
                continue;
            }
            let folder = &town.graph.clusters[town.graph.nodes[town.node[ix] as usize].cluster as usize].path;
            let color = marks.get(&(ix as u32)).copied().unwrap_or_else(|| group_color(&p, folder));
            let tall = block.half.x * 2.0;
            let floors = (block.high / tall).round() as usize;
            for floor in 0..floors {
                let (low, high) = (floor as f32 * tall, (floor + 1) as f32 * tall);
                let color = if floor % 2 == 0 { color } else { lit(color, 0.93) };
                lens.sides(&Block { low, high, ..block }, |side, shape| {
                    let inner = (side == Side::Top && floor + 1 < floors) || (side == Side::Bottom && floor > 0);
                    if !inner {
                        faces.push((shape, shade(side, color)));
                    }
                });
            }
        }
        self.name(&lens, &town, &marks, &figures.iter().map(|one| (one.0, one.4.clone(), one.3)).collect::<Vec<_>>());
        self.plan = Rc::new(self.overview(&town, &lens, &marks, p));
        self.picture = Rc::new(faces);
        self.lens = Some(lens);
    }

    /// What the agent did to each file by now: reading, or editing once it changed it.
    fn marks(&self, p: &Palette) -> HashMap<u32, Hsla> {
        let mut marks = HashMap::new();
        // While it still walks, the next file is untouched.
        let upto = self.stop + usize::from(self.walked >= 1.0);
        for stop in self.stops().iter().take(upto) {
            if stop.kind == ToolKind::Edit || !marks.contains_key(&stop.file) {
                marks.insert(stop.file, p.tool(stop.kind));
            }
        }
        marks
    }

    fn footprints(&self, lens: &Lens, color: Hsla, faces: &mut Vec<(Vec<V2>, Hsla)>) {
        let Some((leg, route)) = &self.way else { return };
        let far = route.length() * ease_in_out(self.walked);
        let mut steps = route.steps((far - 2.2).max(0.0), far - 0.03, STRIDE);
        // The way before this one, as long as the trail still reaches back to it.
        let before = (0..self.stop).rev().filter_map(|stop| self.leg(stop)).find(|other| other != leg);
        if let Some(before) = before.and_then(|before| self.ways.get(&before)) {
            steps.extend(before.steps(before.length() - (2.2 - far).max(0.0), before.length() - 0.03, STRIDE));
        }
        for (at, ahead) in steps {
            let (long, wide) = (ahead * 0.011, ahead.perp() * 0.006);
            let corner = |at: V2| v3(at.x, 0.0, at.y);
            let sole = [at + long + wide, at + long - wide, at - long - wide, at - long + wide].map(corner);
            faces.push((lens.face(&sole), color));
        }
    }

    /// Signs that can be read from here, nearest first, none over another.
    fn name(&mut self, lens: &Lens, town: &Town, marks: &HashMap<u32, Hsla>, people: &[(V2, SharedString, Hsla)]) {
        let from = v2(lens.eye.x, lens.eye.z);
        let size = self.look.size();
        let close: Vec<Block> =
            self.streets.blocks.iter().filter(|block| block.distance(from) < SIGNS + 1.0).copied().collect();
        let mut wanted: Vec<(f32, V3, SharedString, Option<Hsla>, bool)> = Vec::new();
        for (at, name, color) in people {
            wanted.push((-1.0, v3(at.x, TALL * 1.35, at.y), name.clone(), Some(*color), false));
        }
        for (ix, block) in self.streets.blocks.iter().enumerate() {
            let far = block.distance(from);
            if far > SIGNS || far < 0.05 {
                continue;
            }
            // On the wall that faces the eye most.
            let away = from - block.middle;
            let out = if away.x.abs() > away.y.abs() { v2(away.x.signum(), 0.0) } else { v2(0.0, away.y.signum()) };
            let wall = block.middle + v2(out.x * (block.half.x + 0.003), out.y * (block.half.y + 0.003));
            let name = town.graph.nodes[town.node[ix] as usize].name.clone();
            let high = (block.high * 0.8).min(0.3);
            wanted.push((far, v3(wall.x, high, wall.y), name.into(), marks.get(&(ix as u32)).copied(), false));
        }
        for plate in &town.graph.clusters {
            let middle = v2(plate.center.x, plate.center.y);
            let far = middle.distance(from) - plate.radius;
            if far > 0.1 && far < SIGNS * 1.6 && !plate.label.is_empty() {
                let edge = middle + (from - middle).normalized() * plate.radius;
                wanted.push((far * 0.5, v3(edge.x, 0.03, edge.y), plate.label.clone().into(), None, true));
            }
        }
        wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
        self.signs.clear();
        for (_, point, text, mark, folder) in wanted {
            let Some((at, away)) = lens.project(point) else { continue };
            let font = (11.0 / away.max(0.1)).clamp(10.5, 15.0);
            let half = v2(text.chars().count() as f32 * font * 0.29 + 12.0, font * 0.5 + 5.0);
            let inside = at.x > half.x + 8.0 && at.x < size.x - half.x - 8.0 && at.y > 60.0 && at.y < size.y - 120.0;
            let covers = |other: &Sign| {
                let wide = other.text.chars().count() as f32 * other.size * 0.29 + 12.0 + half.x;
                (other.at.x - at.x).abs() < wide && (other.at.y - at.y).abs() < other.size * 0.5 + 6.0 + half.y
            };
            if inside && !self.signs.iter().any(covers) && lens.sees(point, &close) && self.signs.len() < 26 {
                self.signs.push(Sign { at, text, size: font, mark, folder });
            }
        }
    }

    /// The whole town from above, small: folders, touched files, and where the eye is.
    fn overview(&self, town: &Town, lens: &Lens, marks: &HashMap<u32, Hsla>, p: Palette) -> Vec<(V2, f32, Hsla)> {
        let plates = &town.graph.clusters;
        let edge = |low: bool| {
            let bound = |middle: f32, radius: f32| if low { middle - radius } else { middle + radius };
            let pick = if low { f32::min } else { f32::max };
            plates.iter().fold(None, |known: Option<V2>, plate| {
                let at = v2(bound(plate.center.x, plate.radius), bound(plate.center.y, plate.radius));
                Some(known.map_or(at, |known| v2(pick(known.x, at.x), pick(known.y, at.y))))
            })
        };
        let (Some(low), Some(high)) = (edge(true), edge(false)) else { return Vec::new() };
        let scale = (PLAN - 12.0) / (high.x - low.x).max(high.y - low.y).max(0.1);
        // The map's far side is up, as it is for someone who looks along it.
        let at = |point: V2| {
            let off = (point - (low + high) * 0.5) * scale;
            v2(PLAN * 0.5 + off.x, PLAN * 0.5 - off.y)
        };
        let mut squares: Vec<(V2, f32, Hsla)> = plates
            .iter()
            .flat_map(|plate| {
                let color = mix(p.raised, group_color(&p, &plate.path), 0.38);
                let row = plate.radius * scale * 0.72;
                [(at(v2(plate.center.x, plate.center.y)), row, color)]
            })
            .collect();
        for (file, color) in marks {
            squares.push((at(self.streets.blocks[*file as usize].middle), 2.5, *color));
        }
        let eye = v2(lens.eye.x, lens.eye.z);
        let ahead = v2(lens.yaw.sin(), -lens.yaw.cos());
        squares.extend((1..5).map(|step| (at(eye) + ahead * (step as f32 * 3.5), 1.0, p.text)));
        squares.push((at(eye), 3.0, p.text));
        squares
    }

    fn caption(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.stops().len();
        let stop = self.stops().get(self.stop);
        let moment = self.kit.state.read(cx).moment();
        let said = match stop {
            Some(stop) if self.walked < 1.0 => format!("On the way to {}", words::file_name(&stop.path)),
            Some(stop) => stop.said.to_string(),
            None => String::new(),
        };
        let mut notes = Vec::new();
        if let Some(stop) = stop {
            notes.push(format!("Stop {} of {count}", self.stop + 1));
            notes.push(format!("{} ago", words::duration(moment - stop.at)));
            if stop.failed {
                notes.push("this step failed".into());
            }
            if stop.between > 0 {
                let steps = if stop.between == 1 { "search or command" } else { "searches and commands" };
                notes.push(format!("{} {steps} before it", stop.between));
            }
        }
        let color = stop.filter(|_| self.walked >= 1.0).map_or(p.lime, |stop| p.tool(stop.kind));
        let path = stop.map(|stop| stop.path.clone());
        let icon = |name: &'static str| Icon::empty().path(name);
        let playing = self.mode == Mode::Play;
        let buttons = h_flex()
            .gap_1()
            .child(
                Button::new("walk-back")
                    .ghost()
                    .small()
                    .icon(icon("icons/chevron-left.svg"))
                    .tooltip("Previous stop")
                    .on_click(cx.listener(|walk, _, _, cx| walk.step_by(-1, cx))),
            )
            .child(
                Button::new("walk-play")
                    .ghost()
                    .small()
                    .icon(icon(if playing { "icons/pause.svg" } else { "icons/play.svg" }))
                    .tooltip(if playing { "Pause (space)" } else { "Walk its path (space)" })
                    .on_click(cx.listener(|walk, _, _, cx| walk.play(cx))),
            )
            .child(
                Button::new("walk-on")
                    .ghost()
                    .small()
                    .icon(icon("icons/chevron-right.svg"))
                    .tooltip("Next stop")
                    .on_click(cx.listener(|walk, _, _, cx| walk.step_by(1, cx))),
            )
            .child(
                Button::new("walk-live")
                    .ghost()
                    .small()
                    .label("Newest")
                    .selected(self.mode == Mode::Live)
                    .tooltip("Stay with the newest stop")
                    .on_click(cx.listener(|walk, _, _, cx| walk.live(cx))),
            )
            .children(path.map(|path| {
                Button::new("walk-ask").ghost().small().label("Ask").tooltip("Ask about this file").on_click(
                    cx.listener(move |walk, _, _, cx| {
                        let path = path.clone();
                        walk.kit.state.update(cx, |state, cx| state.ask(&path, cx));
                    }),
                )
            }));
        div().absolute().bottom_3().left_0().right_0().flex().justify_center().child(
            parts::card(p)
                .w(px(430.))
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().size(px(9.)).flex_none().rounded(px(2.)).bg(color))
                        .child(div().flex_1().min_w_0().truncate().font_medium().child(said))
                        .child(buttons),
                )
                .child(div().text_xs().text_color(p.muted).truncate().child(notes.join(", "))),
        )
    }

    fn corner(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let names: Vec<(Id, SharedString, usize)> =
            self.agents.iter().map(|agent| (agent.id.clone(), agent.name.clone(), agent.stops.len())).collect();
        let followed = self.followed.clone();
        let view = cx.entity().downgrade();
        let agent = self.traveller();
        let label = agent.map_or_else(|| "No agent".into(), |agent| agent.name.clone());
        let unknown = agent.map_or(0, |agent| agent.unknown);
        let hint = if self.own.is_some() {
            "You walk on your own. Escape goes back to the agent."
        } else {
            "Drag to look around. W A S D or arrow keys to walk on your own."
        };
        parts::card(p)
            .absolute()
            .top_3()
            .left_3()
            .w(px(236.))
            .child(
                h_flex().child(
                    Button::new("walk-agent")
                        .small()
                        .max_w_full()
                        .label(label)
                        .dropdown_caret(true)
                        .tooltip("Choose the agent to follow")
                        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                            for (id, name, stops) in &names {
                                let (view, id) = (view.clone(), id.clone());
                                let text = format!("{name}, {stops} {}", if *stops == 1 { "stop" } else { "stops" });
                                let item = PopupMenuItem::new(text).checked(followed.as_ref() == Some(&id));
                                menu = menu.item(item.on_click(move |_, _, cx| {
                                    view.update(cx, |walk, cx| walk.follow(id.clone(), cx)).ok();
                                }));
                            }
                            menu
                        }),
                ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(parts::legend(p, p.sky, "File it read"))
                    .child(parts::legend(p, p.leaf, "File it edited"))
                    .child(parts::legend(p, p.lime, "The agent and its trail")),
            )
            .child(div().text_xs().text_color(p.muted).child("A taller building is used by more files."))
            .child(div().text_xs().text_color(p.muted).child(hint))
            .when(unknown > 0, |card| {
                let files = if unknown == 1 { "1 step was" } else { &format!("{unknown} steps were") };
                let text = format!("{files} in files the code map does not know.");
                card.child(div().text_xs().text_color(p.muted).child(text))
            })
    }

    fn plan_card(&self, p: Palette) -> impl IntoElement + use<> {
        let squares = self.plan.clone();
        let place = self.district.clone().unwrap_or_else(|| "Between folders".into());
        parts::card(p)
            .absolute()
            .top_3()
            .right_3()
            .w(px(PLAN + 24.0))
            .child(
                gpui_kit::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let mut shapes = Shapes::new(bounds.origin, p);
                        for (at, half, color) in squares.iter() {
                            let corner = |x: f32, y: f32| *at + v2(half * x, half * y);
                            let square = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
                            shapes.face(square, *color);
                        }
                        shapes.paint(window);
                    },
                )
                .size(px(PLAN)),
            )
            .child(div().text_xs().text_color(p.muted).truncate().child(place))
    }

    fn sign(p: Palette, sign: &Sign) -> impl IntoElement + use<> {
        let wide = 260.0;
        div()
            .absolute()
            .left(px(sign.at.x - wide * 0.5))
            .top(px(sign.at.y - sign.size * 0.5 - 5.0))
            .w(px(wide))
            .flex()
            .justify_center()
            .child(
                h_flex()
                    .gap_1()
                    .px_1p5()
                    .py(px(1.))
                    .rounded(px(4.))
                    .text_size(px(sign.size))
                    .when(!sign.folder, |board| board.bg(p.raised).border_1().border_color(p.line_strong))
                    .when(sign.folder, |board| board.text_color(p.muted).font_medium())
                    .children(sign.mark.map(|color| div().size(px(7.)).flex_none().rounded(px(2.)).bg(color)))
                    .child(sign.text.clone()),
            )
    }

    fn hovered(&self, p: Palette) -> Option<impl IntoElement + use<>> {
        let (file, at) = self.hover?;
        let town = self.town.as_ref()?;
        let node = &town.graph.nodes[*town.node.get(file as usize)? as usize];
        let used = match node.degree_in {
            0 => "No file uses it".to_owned(),
            1 => "Used by 1 file".to_owned(),
            count => format!("Used by {count} files"),
        };
        let size = self.look.size();
        Some(
            parts::card(p)
                .absolute()
                .left(px((at.x + 14.0).min(size.x - 300.0).max(0.0)))
                .top(px((at.y + 14.0).min(size.y - 80.0)))
                .max_w(px(290.))
                .p_2()
                .gap_0()
                .text_xs()
                .child(div().truncate().child(node.path.clone()))
                .child(div().text_color(p.muted).child(format!("{used}. Click to ask about it."))),
        )
    }
}

impl Render for Walk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let load = self.kit.library.update(cx, |library, cx| library.town(cx));
        if let Some(instead) = parts::town_message(p, &load, &self.kit.library) {
            self.town = None;
            return instead;
        }
        let Some(town) = load.ready() else { return div().into_any_element() };
        if self.town.as_ref().is_none_or(|known| !Rc::ptr_eq(known, town)) {
            self.settle_in(town.clone());
        }
        if std::mem::take(&mut self.stale) {
            self.sync(cx);
        }
        if self.agents.is_empty() {
            let text = "No agent of this session has read or changed a file yet. The walk starts with the first one.";
            return parts::message(p, text).into_any_element();
        }
        let effects = Settings::get(cx).effects;
        if !effects.motion {
            (self.walked, self.settled) = (1.0, false);
        }
        let dt = self.look.tick();
        let focused = self.focus.is_focused(window);
        let moving = self.advance(dt, focused, cx);
        if self.look.placed() {
            self.draw(p);
        }
        if moving && effects.motion && window.is_window_active() {
            window.request_animation_frame();
        }
        let picture = self.picture.clone();
        let canvas = self.look.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            for (shape, color) in picture.iter() {
                for fan in 0..shape.len().saturating_sub(1) / 2 {
                    let (b, c) = (shape[fan * 2 + 1], shape[fan * 2 + 2]);
                    let d = shape.get(fan * 2 + 3).copied().unwrap_or(c);
                    shapes.face([shape[0], b, c, d], *color);
                }
            }
            shapes.paint(window);
        });
        div()
            .id("walk")
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|walk, event, window, cx| {
                    walk.focus.focus(window, cx);
                    walk.look.down(event);
                }),
            )
            .on_mouse_move(cx.listener(|walk, event, _, cx| {
                let turned = walk.look.moved(event, true);
                let at = walk.look.local(event.position);
                let over = if walk.look.dragging() { None } else { walk.building(at) };
                if turned || over != walk.hover.map(|hover| hover.0) {
                    walk.hover = over.map(|file| (file, at));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|walk, event, _, cx| {
                    let Some(file) = walk.look.up(event).and_then(|at| walk.building(at)) else { return };
                    let Some(town) = &walk.town else { return };
                    let path = town.atlas.files[file as usize].path.clone();
                    walk.kit.state.update(cx, |state, cx| state.ask(&path, cx));
                }),
            )
            .on_mouse_up_out(MouseButton::Left, cx.listener(|walk, _, _, _| walk.look.cancel()))
            .child(canvas)
            .children(self.signs.iter().map(|sign| Self::sign(p, sign)))
            .children(self.hovered(p))
            .child(self.corner(p, cx))
            .child(self.plan_card(p))
            .child(self.caption(p, cx))
            .into_any_element()
    }
}

/// Finds the way of a leg, or a few steps up to the door when there is none.
fn way(streets: &Streets, (from, to): Leg) -> Route {
    let door = streets.door(to as usize);
    from.and_then(|from| streets.route(streets.door(from as usize), door))
        .unwrap_or_else(|| streets.approach(door, streets.blocks[to as usize].middle, 0.7))
}

/// One floor for a file nobody uses, up to seven for the most used one.
fn floors(used_by: u32, most: u32) -> usize {
    1 + (6.0 * (used_by as f32 / most.max(1) as f32).sqrt()).round() as usize
}

/// The colour the code map gives a folder.
fn group_color(p: &Palette, folder: &str) -> Hsla {
    let hues = [p.leaf, p.sky, p.violet, p.amber, p.bark, p.moss, p.accent, p.coral];
    let pick = Rng::from_text(folder).unit() * hues.len() as f32;
    mix(hues[pick as usize % hues.len()], p.line_strong, 0.62)
}

/// A round plate as rows of cells, like on the map.
fn rows(middle: V2, radius: f32) -> impl Iterator<Item = (V2, V2)> {
    const CELLS: f32 = 8.5;
    let cell = radius / CELLS;
    (-8..=8).map(move |row: i32| {
        let half = (CELLS * CELLS - (row * row) as f32).sqrt().floor() + 0.5;
        (middle + v2(0.0, row as f32 * cell), v2(half * cell, cell * 0.5))
    })
}
