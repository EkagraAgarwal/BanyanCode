//! The code map: every file as a block on the plate of its folder, joined by imports and calls.
//!
//! The scene crate lays the files out and answers what to draw at a zoom; this view loads them, keeps the
//! camera, and lights up what agents touch. A block grows with the number of files that use it.

mod city;
mod paths;
#[allow(dead_code)]
mod reveal;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use banyan_client::{
    Api, Change, GraphEdge, GraphFile, GraphNode, MessageBody, Millis, Part, ToolKind, ToolPart, ToolState,
};
use banyan_scene::Camera;
use banyan_scene::anim::frame_dt;
use banyan_scene::graph::{Cluster, Detail, Edge, EdgeInput, FileInput, Graph};
use banyan_scene::math::{Rng, V2, V3, v2, v3};
use gpui_kit::Focusable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AsyncApp, Bounds, Context, Entity, FocusHandle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString, Subscription, Task, WeakEntity, Window,
    canvas, div, px,
};

use self::city::{City, Shape};
use crate::paint::{Shapes, lit, mix, turn_to};
use crate::settings::Settings;
use crate::state::{AppState, Signal, Stage};
use crate::theme::Palette;
use crate::words;

/// How long a touched file stays lit, in milliseconds.
const TOUCH_MS: Millis = 8_000.0;
const MAX_HITS: usize = 8;
/// How often to ask whether the service is done building.
const BUILD_POLL: Duration = Duration::from_millis(700);
/// A lit file fades over TOUCH_MS: while it fades the map redraws at this step.
/// Five frames a second is enough for a fade, and an idle map then costs no
/// more than the rest of the window. Camera and agent moves run at display
/// rate instead; see `step`.
const FRAME_STEP: Duration = Duration::from_millis(200);
/// How far past the edge the built picture is kept, so a pan can shift it
/// instead of rebuilding; past `PAN_SHIFT_MAX` the picture is rebuilt.
const PAN_MARGIN: f32 = 160.0;
const PAN_SHIFT_MAX: f32 = 140.0;
/// Quiet time after the camera last changed before the full picture is rebuilt.
const CAMERA_QUIET: Duration = Duration::from_millis(150);
/// The camera at rest: over a corner, high enough to read the plan.
const YAW: f32 = 0.27;
const PITCH: f32 = 0.78;
const TILT: (f32, f32) = (0.35, 1.45);
const ZOOM: (f32, f32) = (0.5, 2000.0);
/// Room for an agent's coloured dot and the space around it, beside its name.
const DOT: f32 = 24.0;
/// Side of a block, for a file of radius 1.
const SIDE: f32 = 1.45;
/// How far a district plate stands below the ground plane, in world units.
const PLATE_THICK: f32 = 0.03;
/// Folder plates inside a district sit this far above the district plate.
const SUB_TOP: f32 = 0.006;

pub struct CodeMap {
    state: Entity<AppState>,
    focus: FocusHandle,
    search_input: Entity<InputState>,
    camera: Camera,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    last: Instant,
    load: Load,
    graph: Option<Rc<Graph>>,
    symbols: Vec<u32>,
    /// How many files use the most used one.

    /// Height of the highest block, in world units.
    tallest: f32,
    task: Option<Task<()>>,
    /// The folder the map was loaded for.
    directory: String,
    /// The service built the graph again since it was loaded.
    outdated: bool,
    /// The project folder whose files the map shows; they are named from here.
    root: String,
    fitted: bool,
    /// The view the whole map was last fitted to, until the user moves the camera.
    fitted_to: Option<V2>,
    was_map: bool,
    /// The transcripts changed since the last frame.
    stale: bool,
    /// The camera the scene and overlay were built with. A pan only shifts
    /// that picture (see `pan_shift`); turns and zooms rebuild it, coarsely
    /// while they move and in full once the camera rests.
    built_cam: Camera,
    /// Screen shift of the built picture under the current camera, when the
    /// camera only panned since the build. Zero whenever the picture is fresh.
    pan_shift: V2,
    /// The camera at the previous step, to tell a camera still moving from one at rest.
    prev_camera: Camera,
    /// When the camera last changed, for knowing it has settled.
    cam_changed_at: Instant,
    /// Whether the built scene is the reduced one drawn while turning or zooming.
    scene_reduced: bool,
    /// The built scene (paths, blocks, names), reused until its key changes.
    /// Hover, touches and agents live in the overlay, so they never rebuild it.
    scene: Rc<ScenePicture>,
    scene_key: Option<SceneKey>,
    overlay: Rc<OverlayPicture>,
    overlay_key: Option<OverlayKey>,
    graph_gen: u64,
    sel_gen: u64,
    edited_gen: u64,
    depth_order: Rc<Vec<u32>>,
    depth_key: Option<(u64, u32)>,
    /// Floors per file, from how much it is used. Set when a graph is arranged.
    floors_of: Rc<Vec<u32>>,
    drag: Option<Drag>,
    hover: Option<Hover>,
    selected: Option<u32>,
    sel_dist: HashMap<u32, u8>,
    sel_list: Vec<(u32, u8)>,
    path: Vec<u32>,
    break_on: bool,
    break_seeds: HashSet<u32>,
    break_dist: HashMap<u32, u8>,
    break_counts: [usize; 4],
    search_open: bool,
    hits: Vec<u32>,
    hit_ix: usize,
    touches: Vec<Touch>,
    /// Wakes the map when the oldest lit file goes dark, at the moment beside it.
    fade: Option<(Millis, Task<()>)>,
    frame_task: Option<Task<()>>,
    /// A display frame is already asked for, so step must not ask twice.
    next_frame: bool,
    edited: HashSet<u32>,
    notes: HashMap<u32, Note>,
    agents: Vec<Agent>,
    worktree: Vec<String>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, PartialEq)]
enum Load {
    Idle,
    Loading,
    Ready,
    Empty,
    Failed(SharedString),
}

struct Inputs {
    root: String,
    files: Vec<FileInput>,
    edges: Vec<EdgeInput>,
    symbols: Vec<u32>,
}

struct Drag {
    from: Point<Pixels>,
    last: Point<Pixels>,
    moved: bool,
    turns: bool,
}

#[derive(Clone, PartialEq)]
struct Hover {
    at: V2,
    ix: u32,
}

struct Touch {
    node: u32,
    kind: ToolKind,
    at: Millis,
}

struct Note {
    who: String,
    what: String,
    at: Millis,
}

/// A working agent, floating over the file it last touched. `at` eases toward `target`.
struct Agent {
    id: String,
    name: SharedString,
    slot: usize,
    at: V3,
    target: V3,
}

/// Where one file's block was drawn: the middle of its foot and of its roof, half its width and its faces, in pixels.
struct Block {
    ix: u32,
    foot: V2,
    roof: V2,
    half: f32,
    faces: [[V2; 4]; 3],
}

struct Label {
    at: V2,
    text: SharedString,
    /// The text as wide as the text system draws it, in pixels.
    wide: f32,
    kind: LabelKind,
}

/// The scene picture: built paths painted in order, blocks for picking, names.
/// Rebuilt only when its key changes (camera, graph, theme, selection, search).
#[derive(Default)]
struct ScenePicture {
    paths: Rc<Vec<(gpui_kit::Path, Hsla)>>,
    /// The batched shapes the paths were built from, for shifted repainting on a pan.
    shapes: Rc<Vec<Shape>>,
    /// What the scene drew, far to near.
    blocks: Vec<Block>,
    labels: Vec<Label>,
}

/// Hover, touched files and agents. Rebuilt cheaply whenever any of them moves.
#[derive(Default)]
struct OverlayPicture {
    shapes: Vec<Shape>,
    labels: Vec<Label>,
}

/// Everything that can change the scene picture. Hover, the moment and touch
/// ages are deliberately absent: those live in the overlay.
#[derive(Clone, Debug, PartialEq)]
struct SceneKey {
    graph_gen: u64,
    /// Camera bits and palette, hashed together.
    view: u64,
    selected: Option<u32>,
    sel_gen: u64,
    hit: Option<u32>,
    edited_gen: u64,
    three_d: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct OverlayKey {
    graph_gen: u64,
    cam: [u32; 8],
    palette: u64,
    hover: Option<(u32, u32, u32)>,
    agents: u64,
    /// Touch fades advance in steps; replotting the overlay more often than that is wasted work.
    fade_step: i64,
}

fn cam_bits(camera: &Camera) -> [u32; 8] {
    [
        camera.focus[0].value.to_bits(),
        camera.focus[1].value.to_bits(),
        camera.focus[2].value.to_bits(),
        camera.zoom.value.to_bits(),
        camera.yaw.value.to_bits(),
        camera.pitch.value.to_bits(),
        camera.viewport.x.to_bits(),
        camera.viewport.y.to_bits(),
    ]
}

/// Whether two cameras differ only in where they look: panning. Projection is
/// linear, so that only shifts the whole picture by a constant.
fn pan_only(built: &Camera, now: &Camera) -> bool {
    built.zoom.value.to_bits() == now.zoom.value.to_bits()
        && built.yaw.value.to_bits() == now.yaw.value.to_bits()
        && built.pitch.value.to_bits() == now.pitch.value.to_bits()
        && built.viewport == now.viewport
}

/// How far the built picture has moved on screen, or zero when the cameras
/// differ by more than a pan.
fn pan_shift(built: &Camera, now: &Camera) -> V2 {
    if !pan_only(built, now) {
        return v2(0.0, 0.0);
    }
    let focus = v3(built.focus[0].value, built.focus[1].value, built.focus[2].value);
    now.project(focus) - built.project(focus)
}

/// Whether the camera has moved far enough from the built one to rebuild:
/// a pan past the kept margin, or a zoom or turn past a small step. Between
/// steps the built picture stands, so a turn never snaps back to an older one.
fn camera_gate(built: &Camera, now: &Camera, shift: V2) -> bool {
    if built.viewport != now.viewport {
        return true;
    }
    if pan_only(built, now) {
        return shift.length() > PAN_SHIFT_MAX;
    }
    let zoom_moved = (now.zoom.value - built.zoom.value).abs() > built.zoom.value.abs() * 0.02;
    let yaw_moved = (now.yaw.value - built.yaw.value).abs() > 0.005;
    let pitch_moved = (now.pitch.value - built.pitch.value).abs() > 0.005;
    zoom_moved || yaw_moved || pitch_moved
}

/// Hash of the palette colours the map paints with, so a theme flip rebuilds once.
fn palette_key(p: &Palette) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let colors = [
        p.bg,
        p.text,
        p.muted,
        p.line,
        p.line_strong,
        p.accent,
        p.amber,
        p.coral,
        p.leaf,
        p.sky,
        p.violet,
        p.bark,
        p.moss,
        p.lime,
    ];
    for color in colors {
        let rgb = color.to_rgb();
        for part in [rgb.r, rgb.g, rgb.b, rgb.a] {
            hash ^= f64::from(part).to_bits();
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

fn view_key(cam: [u32; 8], palette: u64) -> u64 {
    let mut hash = palette;
    for part in cam {
        hash ^= u64::from(part);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn scene_key_of(
    graph_gen: u64,
    view: u64,
    selected: Option<u32>,
    sel_gen: u64,
    hit: Option<u32>,
    edited_gen: u64,
    three_d: bool,
) -> SceneKey {
    SceneKey { graph_gen, view, selected, sel_gen, hit, edited_gen, three_d }
}

/// The view part of the scene key, with the reduced picture (plates and large
/// blocks only, while the camera moves) folded in.
fn scene_view(cam: [u32; 8], pal: u64, reduced: bool) -> u64 {
    let view = view_key(cam, pal);
    if reduced { view ^ 0x9e37_79b9_7f4a_7c15 } else { view }
}

fn overlay_key_of(
    graph_gen: u64,
    cam: [u32; 8],
    palette: u64,
    hover: Option<(u32, u32, u32)>,
    agents: u64,
    fade_step: i64,
) -> OverlayKey {
    OverlayKey { graph_gen, cam, palette, hover, agents, fade_step }
}

#[derive(Clone, Copy, PartialEq)]
enum LabelKind {
    Folder,
    /// A folder's name on top of its blocks.
    Backed,
    File,
    Agent(usize),
}

impl CodeMap {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find a file"));
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Store(Change::Inbox(_) | Change::Catalog) => {}
                Signal::Store(change) => {
                    this.outdated |= matches!(change, Change::Rpc { name, data } if this.rebuilt(name, data));
                    this.stale = true;
                    cx.notify();
                }
                Signal::Active | Signal::Playhead | Signal::Focus => {
                    this.stale = true;
                    cx.notify();
                }
                Signal::Stage => {
                    this.was_map &= this.state.read(cx).stage == Stage::Map;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe(&search_input, |this, _, event, cx| match event {
                InputEvent::Change => this.refresh_hits(cx),
                InputEvent::PressEnter { .. } => this.fly_to_hit(cx),
                _ => {}
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
            // Coming back to the front restarts motion that stopped while away.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.last = Instant::now();
                    cx.notify();
                }
            }),
        ];
        let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 80.0);
        camera.yaw.snap(YAW);
        camera.pitch.snap(PITCH);
        let prev_camera = camera.clone();
        let mut map = Self {
            state,
            focus: cx.focus_handle(),
            search_input,
            camera,
            bounds: Rc::default(),
            last: Instant::now(),
            load: Load::Idle,
            graph: None,
            symbols: Vec::new(),

            tallest: 0.0,
            task: None,
            directory: String::new(),
            outdated: false,
            root: String::new(),
            fitted: false,
            fitted_to: None,
            was_map: false,
            stale: true,
            built_cam: Camera::new(v3(0.0, 0.0, 0.0), 1.0),
            pan_shift: v2(0.0, 0.0),
            prev_camera,
            cam_changed_at: Instant::now(),
            scene_reduced: false,
            scene: Rc::default(),
            scene_key: None,
            overlay: Rc::default(),
            overlay_key: None,
            graph_gen: 0,
            sel_gen: 0,
            edited_gen: 0,
            depth_order: Rc::default(),
            depth_key: None,
            floors_of: Rc::default(),
            drag: None,
            hover: None,
            selected: None,
            sel_dist: HashMap::new(),
            sel_list: Vec::new(),
            path: Vec::new(),
            break_on: false,
            break_seeds: HashSet::new(),
            break_dist: HashMap::new(),
            break_counts: [0; 4],
            search_open: false,
            hits: Vec::new(),
            hit_ix: 0,
            touches: Vec::new(),
            fade: None,
            frame_task: None,
            next_frame: false,
            edited: HashSet::new(),
            notes: HashMap::new(),
            agents: Vec::new(),
            worktree: Vec::new(),
            _subscriptions: subscriptions,
        };
        // In the demo the graph is already at hand; lay it out straight away.
        if let Some(seed) = map.state.read(cx).demo.clone() {
            map.worktree = seed.diffs.iter().map(|diff| diff.file.clone()).collect();
            map.load = Load::Loading;
            map.root = map.state.read(cx).directory.clone();
            let inputs = inputs_from(&map.root, seed.files.clone(), seed.nodes.clone(), seed.edges.clone());
            map.task = Some(cx.spawn(async move |this, cx| Self::arrange(this, inputs, cx).await));
        }
        map
    }

    /// Lays the files out on a background thread and shows them.
    async fn arrange(this: WeakEntity<Self>, inputs: Inputs, cx: &mut AsyncApp) {
        let (graph, symbols, root) = cx
            .background_executor()
            .spawn(async move {
                let paths: Vec<String> = inputs.files.iter().map(|file| file.path.clone()).collect();
                let graph = Graph::layout_framed(inputs.files, inputs.edges, 2, city_aspect());
                let symbols = arrange_symbols(&graph, &paths, &inputs.symbols);
                (graph, symbols, inputs.root)
            })
            .await;
        this.update(cx, |this, cx| {
            let ranked = rank_floors(&graph);
            let heights = graph.nodes.iter().zip(&ranked).map(|(node, floors)| {
                // One more for the roof of a changed file.
                node.radius * SIDE * (floors + 1) as f32
            });
            this.tallest = heights.fold(0.0, f32::max);
            let kept = this.graph.as_ref().zip(this.selected).map(|(old, ix)| old.nodes[ix as usize].path.clone());
            let kept = kept.and_then(|path| graph.index_of(&path));
            this.fitted &= this.graph.is_some();
            this.graph = Some(Rc::new(graph));
            this.symbols = symbols;
            this.root = root;
            this.load = Load::Ready;
            this.graph_gen += 1;
            this.scene_key = None;
            this.overlay_key = None;
            this.depth_key = None;
            this.floors_of = Rc::new(ranked);
            this.stale = true;
            this.hover = None;
            this.scene = Rc::default();
            this.overlay = Rc::default();
            this.select(kept, cx);
            this.refresh_hits(cx);
        })
        .ok();
    }

    /// Whether an event says that the service finished building this folder's graph.
    fn rebuilt(&self, name: &str, data: &serde_json::Value) -> bool {
        let root = data["root"].as_str().unwrap_or(&self.directory);
        name == "banyancode.codegraph.build"
            && data["status"] == "completed"
            && (paths::holds(root, &self.directory) || paths::holds(root, &self.root))
    }

    /// Takes everything off the map, for another folder.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.graph = None;
        self.graph_gen += 1;
        self.scene = Rc::default();
        self.scene_key = None;
        self.overlay = Rc::default();
        self.overlay_key = None;
        self.depth_key = None;
        self.floors_of = Rc::default();
        self.agents.clear();
        self.touches.clear();
        self.edited.clear();
        self.notes.clear();
        self.break_seeds.clear();
        self.break_dist.clear();
        self.break_counts = [0; 4];
        self.hits.clear();
        self.hover = None;
        self.select(None, cx);
    }

    /// Loads the graph of the open folder from the service, building it first when `build` is set.
    fn start_fetch(&mut self, cx: &mut Context<Self>, build: bool) {
        let state = self.state.read(cx);
        let Some(api) = state.api.clone() else { return };
        let dir = state.directory.clone();
        if self.directory != dir {
            self.clear(cx);
            self.directory = dir.clone();
        }
        self.outdated = false;
        self.load = Load::Loading;
        self.task = Some(cx.spawn(async move |this, cx| {
            let fetched = fetch_inputs(&api, &dir, build, cx).await;
            let failed = match fetched {
                Ok(inputs) => return Self::arrange(this, inputs, cx).await,
                Err(Fetch::Empty) => Load::Empty,
                Err(Fetch::Failed(reason)) => Load::Failed(reason.into()),
            };
            this.update(cx, |this, cx| {
                this.load = failed;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Asks for the next touch-fade frame, at most one every FRAME_STEP.
    fn schedule_frame(&mut self, cx: &mut Context<Self>) {
        if self.frame_task.is_some() {
            return;
        }
        self.frame_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FRAME_STEP).await;
            this.update(cx, |this, cx| {
                this.frame_task = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Asks for the next display frame, for camera and agent moves.
    fn schedule_next_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.next_frame {
            return;
        }
        self.next_frame = true;
        let this = cx.entity();
        window.on_next_frame(move |_, cx| {
            this.update(cx, |this, cx| {
                this.next_frame = false;
                cx.notify();
            });
        });
    }

    /// Advances the camera and the agents, and works out this frame's picture.
    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let effects = Settings::get(cx).effects;
        let state = self.state.read(cx);
        let (moment, is_map, live) = (state.moment(), state.stage == Stage::Map, state.is_live());
        let other = self.load == Load::Idle || self.directory != state.directory;
        let connected = state.api.is_some();
        if is_map && !self.was_map {
            self.focus.focus(window, cx);
        }
        self.was_map = is_map;
        if is_map && connected && (other || (self.outdated && self.load != Load::Loading)) {
            self.start_fetch(cx, false);
        }
        if std::mem::take(&mut self.stale) {
            self.sync(cx);
        }
        let dt = frame_dt(self.last.elapsed().as_secs_f32());
        self.last = Instant::now();

        let size = self.bounds.get().size;
        self.camera.viewport = v2(f32::from(size.width).max(1.0), f32::from(size.height).max(1.0));
        if !effects.three_d {
            turn_to(&mut self.camera, YAW, PITCH);
        }
        let first = self.graph.is_some() && !self.fitted && size.width > px(10.0);
        let resized = self.fitted && self.fitted_to.is_some_and(|size| size != self.camera.viewport);
        if first || resized {
            self.fit_all();
            self.fitted = true;
        }
        let dt = if first || resized || !effects.motion { 10.0 } else { dt };
        let camera_moving = self.camera.step(dt);
        let mut moving = camera_moving;
        let keep = (-dt * 5.0).exp();
        for agent in &mut self.agents {
            agent.at = agent.target + (agent.at - agent.target) * keep;
            moving |= agent.at.distance(agent.target) > 0.01;
        }
        let ends = self.touches.iter().filter(|_| live).map(|touch| touch.at + TOUCH_MS);
        let end = ends.filter(|end| (0.0..TOUCH_MS).contains(&(end - moment))).min_by(f64::total_cmp);
        self.darken_at(end, moment, cx);
        let palette = Palette::of(cx);
        let hit = self.search_open.then(|| self.hits.get(self.hit_ix).copied()).flatten();
        let now = Instant::now();
        if cam_bits(&self.camera) != cam_bits(&self.prev_camera) {
            self.cam_changed_at = now;
        }
        let quiet = now.duration_since(self.cam_changed_at) >= CAMERA_QUIET && !camera_moving && self.drag.is_none();
        let zoom_turn_changed =
            (self.camera.zoom.value.to_bits(), self.camera.yaw.value.to_bits(), self.camera.pitch.value.to_bits())
                != (
                    self.prev_camera.zoom.value.to_bits(),
                    self.prev_camera.yaw.value.to_bits(),
                    self.prev_camera.pitch.value.to_bits(),
                );
        let turning = self.drag.as_ref().is_some_and(|drag| drag.turns);
        let reduced = !quiet && (camera_moving || turning || zoom_turn_changed);
        let pal = palette_key(&palette);
        let mut skey = scene_key_of(
            self.graph_gen,
            scene_view(cam_bits(&self.built_cam), pal, reduced),
            self.selected,
            self.sel_gen,
            hit,
            self.edited_gen,
            effects.three_d,
        );
        self.pan_shift = pan_shift(&self.built_cam, &self.camera);
        let rebuild = self.scene_key != Some(skey.clone())
            || camera_gate(&self.built_cam, &self.camera, self.pan_shift)
            || (quiet && cam_bits(&self.built_cam) != cam_bits(&self.camera));
        if rebuild {
            self.built_cam = self.camera.clone();
            self.pan_shift = v2(0.0, 0.0);
            skey = scene_key_of(
                self.graph_gen,
                scene_view(cam_bits(&self.built_cam), pal, reduced),
                self.selected,
                self.sel_gen,
                hit,
                self.edited_gen,
                effects.three_d,
            );
            self.scene_key = Some(skey);
            self.build_scene(&palette, reduced, window);
        }
        self.prev_camera = self.camera.clone();
        let cam = cam_bits(&self.built_cam);
        // The map may have moved under a pointer that stays.
        if let Some(at) = self.hover.as_ref().map(|hover| hover.at) {
            self.hover = pick(&self.scene.blocks, at - self.pan_shift).map(|ix| Hover { at, ix });
        }
        let okey = overlay_key_of(
            self.graph_gen,
            cam,
            pal,
            self.hover.as_ref().map(|hover| (hover.ix, hover.at.x.to_bits(), hover.at.y.to_bits())),
            self.agent_sig(),
            self.fade_step(moment),
        );
        if self.overlay_key != Some(okey.clone()) {
            self.overlay_key = Some(okey);
            self.build_overlay(&palette, moment, window);
        }
        if window.is_window_active() {
            // A shifted or reduced picture also needs a later frame, to rebuild
            // it in full once the camera has rested.
            let stale_picture = self.scene_reduced || self.pan_shift.x != 0.0 || self.pan_shift.y != 0.0;
            if effects.motion && moving {
                self.schedule_next_frame(window, cx);
            } else if end.is_some() || (stale_picture && self.drag.is_none()) {
                self.schedule_frame(cx);
            }
        }
    }

    /// Reads the agents again once a file stops being lit. Without motion no other frame would show it.
    fn darken_at(&mut self, end: Option<Millis>, moment: Millis, cx: &mut Context<Self>) {
        if self.fade.as_ref().map(|fade| fade.0) == end {
            return;
        }
        self.fade = end.map(|end| {
            let wait = Duration::from_secs_f64((end - moment + 20.0) / 1000.0);
            let wake = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    this.stale = true;
                    cx.notify();
                })
                .ok();
            });
            (end, wake)
        });
    }

    /// Floors for one file, from the rank table set when the graph was arranged.
    fn floors_at(&self, ix: u32) -> usize {
        self.floors_of.get(ix as usize).copied().unwrap_or(1) as usize
    }

    /// How tall a block is drawn, busy files taller from far out.
    fn drawn_height(&self, floors: usize, roofed: bool, half: f32) -> f32 {
        let levels = floors + roofed as usize;
        let mut h = half * 2.0 * levels as f32;
        let px = h * self.built_cam.zoom.value * self.built_cam.pitch.value.sin().abs();
        if floors >= 3 && px > 0.0 {
            h *= (18.0 / px).clamp(1.0, 2.5);
        }
        h
    }

    /// A cheap signature of where agents stand and head, for the overlay key.
    fn agent_sig(&self) -> u64 {
        let mut hash = self.agents.len() as u64;
        for agent in &self.agents {
            let mix = |hash: &mut u64, value: f32| {
                *hash ^= (value * 20.0).round() as i64 as u64;
                *hash = hash.wrapping_mul(0x0100_0000_01b3);
            };
            hash ^= agent.id.bytes().fold(0u64, |h, byte| h.wrapping_mul(31) ^ u64::from(byte));
            mix(&mut hash, agent.at.x);
            mix(&mut hash, agent.at.y);
            mix(&mut hash, agent.at.z);
            mix(&mut hash, agent.target.x);
            mix(&mut hash, agent.target.y);
            mix(&mut hash, agent.target.z);
        }
        hash
    }

    /// The touch fade in 50ms steps, or 0 when nothing is lit.
    fn fade_step(&self, moment: Millis) -> i64 {
        let lit = self.touches.iter().any(|touch| touch.at <= moment && moment - touch.at < TOUCH_MS);
        if lit { (moment / 200.0) as i64 } else { 0 }
    }

    fn fit_all(&mut self) {
        let Some(graph) = &self.graph else { return };
        let corners = graph.clusters.iter().flat_map(|cluster| {
            if cluster.flat {
                let (at, h) = (cluster.center, cluster.half);
                [(-h.x, -h.y), (h.x, -h.y), (h.x, h.y), (-h.x, h.y)].map(|(x, y)| v3(at.x + x, 0.0, at.y + y))
            } else {
                let (at, r) = (cluster.center, cluster.radius);
                [(-r, -r), (r, -r), (r, r), (-r, r)].map(|(x, y)| v3(at.x + x, 0.0, at.y + y))
            }
        });
        let roofs: Vec<V3> = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(ix, node)| {
                let height = node.radius * SIDE * self.floors_at(ix as u32) as f32;
                v3(node.at.x, height, node.at.y)
            })
            .collect();
        self.camera.fit(corners.chain(roofs), 18.0);
        self.fitted_to = Some(self.camera.viewport);
    }

    /// Asks the graph what is in view. The budget covers every file, so the
    /// scene draws flat tiles at rest instead of dropping files altogether.
    fn compute_detail(&self, graph: &Graph) -> Detail {
        let view = &self.built_cam;
        let size = view.viewport;
        // A tall block still shows when its foot is just below the view.
        let up = view.project(v3(0.0, 0.0, 0.0)).y - view.project(v3(0.0, self.tallest, 0.0)).y;
        let bottom = size.y + up;
        let corners = [v2(0.0, 0.0), v2(size.x, 0.0), v2(0.0, bottom), v2(size.x, bottom)];
        let corners = corners.map(|corner| view.ground(corner));
        let low = corners.iter().fold(v2(f32::MAX, f32::MAX), |low, at| v2(low.x.min(at.x), low.y.min(at.z)));
        let high = corners.iter().fold(v2(f32::MIN, f32::MIN), |high, at| v2(high.x.max(at.x), high.y.max(at.z)));
        let budget = (graph.nodes.len() * 2 + 2048).clamp(512, 120_000);
        graph.detail(low, high, view.zoom.value.max(0.001), budget)
    }

    /// Builds the scene picture. Called only when its key changed, so an idle
    /// or merely hovered map reuses the paths built here at no cost.
    fn build_scene(&mut self, p: &Palette, reduced: bool, window: &Window) {
        self.scene_reduced = reduced;
        let Some(graph) = self.graph.clone() else {
            self.scene = Rc::default();
            return;
        };
        let detail = self.compute_detail(&graph);
        let mut city = City::new(&self.built_cam);
        let zoom = self.built_cam.zoom.value;
        let ground = |ix: u32| {
            let at = graph.nodes[ix as usize].at;
            v2(at.x, at.y)
        };
        let size = self.built_cam.viewport;

        // District plates carry the resting picture: one flat rectangle each,
        // in a clear colour, with folder plates inside once zoomed in enough.
        for cluster in plates(&graph, &self.built_cam) {
            let middle = v2(cluster.center.x, cluster.center.y);
            let at = city.at(middle, 0.0);
            let reach = cluster.radius * zoom + 40.0;
            if at.x < -reach || at.y < -reach || at.x > size.x + reach || at.y > size.y + reach {
                continue;
            }
            let color = cluster_color(p, cluster);
            if cluster.flat {
                let low = v2(middle.x - cluster.half.x, middle.y - cluster.half.y);
                let high = v2(middle.x + cluster.half.x, middle.y + cluster.half.y);
                // The plate is a darker shade of the district colour, so the
                // bright blocks on it read as a built-up city.
                city.rect_plate(low, high, PLATE_THICK, mix(color, p.bg, 0.48));
                for sub in &cluster.subs {
                    let wide = (sub.high.x - sub.low.x) * zoom;
                    if wide > 26.0 {
                        city.flat_rect(sub.low, sub.high, SUB_TOP, mix(color, p.bg, 0.24));
                    }
                }
            } else {
                let radius = cluster.radius * zoom;
                if radius < 2.0 {
                    continue;
                }
                let plate_color = mix(color, p.bg, 0.30);
                city.plate(middle, cluster.radius, (cluster.radius * 0.08).min(9.0 / zoom), plate_color);
            }
        }

        let hit = self.search_open.then(|| self.hits.get(self.hit_ix).copied()).flatten();
        let named = self.selected.into_iter().chain(hit).chain(self.path.iter().copied());
        let mut drawn: Vec<u32> = detail.nodes.clone();
        let mut known: HashSet<u32> = drawn.iter().copied().collect();
        drawn.extend(named.filter(|ix| known.insert(*ix)));
        // Far to near depends only on the turn, so the order is reused while panning.
        let yaw_bits = self.built_cam.yaw.value.to_bits();
        if self.depth_key != Some((self.graph_gen, yaw_bits)) {
            self.depth_key = Some((self.graph_gen, yaw_bits));
            let mut order: Vec<u32> = (0..graph.nodes.len() as u32).collect();
            order.sort_by(|a, b| {
                self.built_cam
                    .depth(graph.nodes[*b as usize].at)
                    .total_cmp(&self.built_cam.depth(graph.nodes[*a as usize].at))
            });
            self.depth_order = Rc::new(order);
        }
        let mut shown = vec![false; graph.nodes.len()];
        for ix in drawn.iter() {
            shown[*ix as usize] = true;
        }
        let drawn: Vec<u32> = self.depth_order.iter().copied().filter(|ix| shown[*ix as usize]).collect();

        let asking = self.selected.is_some() || self.break_on;
        let edges: Vec<Edge> = detail.edges.iter().map(|ix| graph.edges[*ix as usize]).collect();
        // Plain links are never drawn: they read as scribble between the blocks.
        // Asked-about files get arcs below instead.

        let half = |ix: u32| graph.nodes[ix as usize].radius * SIDE * 0.5;
        let height = |ix: u32| half(ix) * 2.0 * self.floors_at(ix) as f32;
        for ix in &drawn {
            let outline = [
                (Some(*ix) == self.selected).then_some(p.text),
                (Some(*ix) == hit).then_some(p.accent),
                self.path.contains(ix).then_some(p.accent),
            ];
            if let Some(color) = outline.into_iter().flatten().next() {
                city.outline(ground(*ix), half(*ix) + 5.0 / zoom, 2.0, color);
            }
        }
        let mut blocks: Vec<Block> = Vec::with_capacity(drawn.len());
        let pitch_sin = self.built_cam.pitch.value.sin().abs();
        for ix in &drawn {
            let color = self.color(p, &graph, *ix);
            let floors = self.floors_at(*ix);
            // A changed file wears its change as a roof.
            let roofed = self.edited.contains(ix) && !asking;
            let (middle, half) = (ground(*ix), half(*ix));
            let block_h = self.drawn_height(floors, roofed, half);
            // While turning or zooming, only plates (above) and blocks taller
            // than one floor or at least about 5 px wide are drawn; the full
            // picture returns when the camera rests.
            if reduced && floors <= 1 && half * 2.0 * zoom < 5.0 && !roofed {
                continue;
            }
            // A block too small on screen to show its sides reads as a flat tile instead.
            if block_h * zoom * pitch_sin >= 2.0 && (half * 2.0 * zoom >= 6.0 || floors >= 3) {
                city.tower_h(middle, half, 0.0, block_h, color, if roofed { p.leaf } else { color });
            } else if roofed {
                city.tile(middle, half, 0.0, p.leaf);
            } else {
                city.tile(middle, half, 0.0, color);
            }
            let (foot, roof) = (city.at(middle, 0.0), city.at(middle, block_h));
            let faces = city.faces_at(middle, half, 0.0, block_h);
            blocks.push(Block { ix: *ix, foot, roof, half: half * zoom, faces });
        }
        if asking {
            // Arcs only cross one step boundary, outward from the file asked about:
            // a direct dependent pointing at what it depends on. Links inside one
            // step would arc the whole city and hide the answer.
            let step_of = |ix: u32| {
                if self.break_on {
                    self.break_seeds.contains(&ix).then_some(0).or_else(|| self.break_dist.get(&ix).copied())
                } else {
                    (Some(ix) == self.selected).then_some(0).or_else(|| self.sel_dist.get(&ix).copied())
                }
            };
            let mut arcs: Vec<(u8, f32, Edge)> = edges
                .iter()
                .filter_map(|edge| {
                    let step = arc_step(step_of(edge.from)?, step_of(edge.to)?, self.break_on)?;
                    Some((step, edge.weight, *edge))
                })
                .collect();
            arcs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.total_cmp(&a.1)));
            // A hub can have more direct dependents than arcs the eye can sort out.
            arcs.truncate(if self.break_on { 100 } else { 64 });
            for (step, _, edge) in arcs {
                let end = |ix: u32| (ground(ix), height(ix));
                let (width, alpha) = match step {
                    1 => (1.5, 0.9),
                    2 => (1.0, 0.35),
                    _ => (1.0, 0.2),
                };
                let color = (if self.break_on { p.amber } else { p.accent }).opacity(alpha);
                city.arc(end(edge.from), end(edge.to), width, color);
            }
        }
        for pair in self.path.windows(2) {
            city.arc((ground(pair[0]), height(pair[0])), (ground(pair[1]), height(pair[1])), 2.5, p.accent);
        }
        let labels = self.name(&city, &graph, hit, &detail, &blocks, window);
        let batches = batch_shapes(
            std::mem::take(&mut city.shapes),
            v2(-PAN_MARGIN, -PAN_MARGIN),
            self.built_cam.viewport + v2(PAN_MARGIN, PAN_MARGIN),
        );
        city.shapes = batches.into_iter().flatten().collect();
        let bounds = self.bounds.get();
        // The paths are clipped to the view: margin shapes only ever show in a
        // shifted repaint, which paints the geometry, not these paths.
        let mut shapes = Shapes::new(bounds, *p);
        city::paint(&city.shapes, &mut shapes);
        let paths = shapes.build_paths();
        self.scene = Rc::new(ScenePicture { paths: Rc::new(paths), shapes: Rc::new(city.shapes), blocks, labels });
    }

    /// Builds the overlay: touches lighting up, the hovered block, and agents.
    /// Cheap, and the only picture a hover or a streaming chat rebuilds.
    fn build_overlay(&mut self, p: &Palette, moment: Millis, window: &Window) {
        let mut city = City::new(&self.built_cam);
        let zoom = self.built_cam.zoom.value;
        let Some(graph) = self.graph.clone() else {
            self.overlay = Rc::default();
            return;
        };
        let ground = |ix: u32| {
            let at = graph.nodes[ix as usize].at;
            v2(at.x, at.y)
        };
        let half = |ix: u32| graph.nodes[ix as usize].radius * SIDE * 0.5;
        let asking = self.selected.is_some() || self.break_on;
        let recent: HashMap<u32, (ToolKind, f32)> = self
            .touches
            .iter()
            .filter(|touch| touch.at <= moment && moment - touch.at < TOUCH_MS)
            .map(|touch| (touch.node, (touch.kind, ((moment - touch.at) / TOUCH_MS) as f32)))
            .collect();
        for (ix, (kind, age)) in &recent {
            if graph.nodes.get(*ix as usize).is_none() {
                continue;
            }
            let mixed = mix(p.tool(*kind), p.bg, age * 0.45);
            let floors = self.floors_at(*ix);
            let roofed = self.edited.contains(ix) && !asking;
            let h = self.drawn_height(floors, roofed, half(*ix));
            city.tower_h(ground(*ix), half(*ix), 0.0, h, mixed, if roofed { p.leaf } else { mixed });
            city.outline(ground(*ix), half(*ix) + (3.0 + age * 16.0) / zoom, 1.5, mixed);
        }
        if let Some(hover) = self.hover.as_ref()
            && let Some(node) = graph.nodes.get(hover.ix as usize)
        {
            let middle = v2(node.at.x, node.at.y);
            let half = half(hover.ix);
            let roofed = self.edited.contains(&hover.ix) && !asking;
            let h = self.drawn_height(self.floors_at(hover.ix), roofed, half);
            let base = cluster_color(p, &graph.clusters[node.cluster as usize]);
            // Lighten the block and outline its roof, where the eye is looking.
            city.tower_h(middle, half, 0.0, h, lit(base, 1.30), lit(if roofed { p.leaf } else { base }, 1.30));
            city.outline_at(middle, half + 2.0 / zoom, 1.8, p.text, h);
            if self.break_on && self.break_seeds.contains(&hover.ix) {
                city.outline_at(middle, half + 5.0 / zoom, 1.8, p.amber, h);
            }
        }
        let mut labels: Vec<Label> = Vec::new();
        for agent in &self.agents {
            let size = 5.0 / zoom;
            let at = v2(agent.at.x, agent.at.z);
            city.tower(at, size, agent.at.y + size * 2.0, &[agent_color(*p, agent.slot)]);
            let mut label = city.at(at, agent.at.y + size * 5.0) - v2(0.0, 12.0);
            let view = self.built_cam.viewport;
            let wide = text_width(window, &agent.name, true);
            if label.x > 0.0 && label.x < view.x {
                let side = (wide + DOT) * 0.5 + 4.0;
                label.x = label.x.min(view.x - side).max(side);
            }
            let covers = |label: V2, other: &Label| {
                (other.at.y - label.y).abs() < 17.0 && (other.at.x - label.x).abs() < (other.wide + wide) * 0.5 + DOT
            };
            while labels.iter().chain(self.scene.labels.iter()).any(|other| covers(label, other)) {
                label.y -= 17.0;
            }
            labels.push(Label { at: label, text: agent.name.clone(), wide, kind: LabelKind::Agent(agent.slot) });
        }
        self.overlay = Rc::new(OverlayPicture { shapes: city.shapes, labels });
    }

    /// Names the picked file, then districts and folders (largest first), then
    /// files, leaving out what would cover a name already there. District names
    /// sit on the free strip at a plate's near edge, with no box, and only where
    /// no block is under them; file names keep a tight backing, at most about
    /// fourteen at once and only on blocks wide enough to carry one.
    fn name(
        &self,
        city: &City,
        graph: &Graph,
        hit: Option<u32>,
        detail: &Detail,
        blocks: &[Block],
        window: &Window,
    ) -> Vec<Label> {
        let mut labels: Vec<Label> = Vec::new();
        let size = self.built_cam.viewport;
        let mut taken: Vec<(V2, f32)> = Vec::new();
        // The buttons in the corners have no ground of their own.
        taken.extend([(v2(100.0, 22.0), 200.0), (v2(size.x - 36.0, size.y - 22.0), 72.0)]);
        let mut cache: HashMap<(String, bool), f32> = HashMap::new();
        let mut place = |at: V2, text: String, text_w: f32, kind: LabelKind| {
            // Collision boxes carry the backing a file name sits on, plus a
            // gap, so no two names touch. Nothing is cut off at the view edge.
            let wide = match kind {
                LabelKind::Folder => text_w + 4.0,
                LabelKind::File | LabelKind::Backed => text_w + 14.0,
                LabelKind::Agent(_) => text_w,
            };
            let clear =
                |(other, w): &(V2, f32)| (other.x - at.x).abs() > (w + wide) * 0.5 || (other.y - at.y).abs() > 17.0;
            let side = wide * 0.5 + 4.0;
            let inside = at.x > side && at.x < size.x - side && at.y > 12.0 && at.y < size.y - 16.0;
            if inside && taken.iter().all(clear) {
                taken.push((at, wide));
                labels.push(Label { at, text: text.into(), wide: text_w, kind });
                return true;
            }
            false
        };
        let centre = size * 0.5;
        let near = self.built_cam.ground(centre + v2(0.0, 1.0)) - self.built_cam.ground(centre);
        let near = v2(near.x, near.z).normalized();
        let needed: HashSet<u32> = self
            .selected
            .into_iter()
            .chain(hit)
            .chain(self.path.iter().copied())
            .chain(detail.node_labels.iter().take(120).copied())
            .collect();
        let block_of: HashMap<u32, &Block> =
            blocks.iter().filter(|block| needed.contains(&block.ix)).map(|block| (block.ix, block)).collect();
        let roof = |ix: u32| block_of.get(&ix).map(|block| block.roof - v2(0.0, block.half * 0.7 + 10.0));
        let mut files_shown = 0usize;
        for ix in self.selected.into_iter().chain(hit).chain(self.path.iter().copied()) {
            if let Some(at) = roof(ix) {
                let text = cut_to(window, &mut cache, &graph.nodes[ix as usize].name, false, 240.0);
                let wide = cached_width(window, &mut cache, &text, false);
                if place(at, text, wide, LabelKind::File) {
                    files_shown += 1;
                }
            }
        }
        // Blocks by district, for keeping district names off them.
        let mut by_district: HashMap<u32, Vec<&Block>> = HashMap::new();
        for block in blocks {
            by_district.entry(graph.nodes[block.ix as usize].cluster).or_default().push(block);
        }
        let district_at = |cluster: &Cluster, text_w: f32| {
            if cluster.flat {
                district_anchor(&self.built_cam, city, cluster, text_w)
            } else if cluster.radius * self.built_cam.zoom.value >= 30.0 {
                let edge = v2(cluster.center.x, cluster.center.y) + near * (cluster.radius * 1.12);
                Some(city.at(edge, 0.0) + v2(0.0, 14.0))
            } else {
                None
            }
        };
        // A hovered file's district is named even where the plate has no room.
        if let Some(ref hover) = self.hover
            && let Some(node) = graph.nodes.get(hover.ix as usize)
        {
            let cluster = &graph.clusters[node.cluster as usize];
            let text = cut_to(window, &mut cache, &cluster.label, true, 240.0);
            let wide = cached_width(window, &mut cache, &text, true);
            let at = district_at(cluster, wide).unwrap_or(hover.at - v2(0.0, 26.0));
            place(at, text, wide, LabelKind::Folder);
        }
        let mut folders: Vec<(usize, &Cluster)> = graph.clusters.iter().enumerate().collect();
        folders.sort_by_key(|(_, cluster)| std::cmp::Reverse(cluster.members.len()));
        for (ix, cluster) in folders {
            let text = cut_to(window, &mut cache, &cluster.label, true, 240.0);
            let wide = cached_width(window, &mut cache, &text, true);
            let Some(at) = district_at(cluster, wide) else { continue };
            let own = by_district.get(&(ix as u32));
            let over = own.is_some_and(|own| over_blocks(at, wide, own));
            // From far away the blocks fill the plate, so the name gets a backing to stay readable.
            place(at, text, wide, if over { LabelKind::Backed } else { LabelKind::Folder });
        }
        for ix in detail.node_labels.iter().take(120) {
            if files_shown >= 14 {
                break;
            }
            // The label list is busiest file first; only blocks wide enough for
            // the words are named.
            if let Some(at) = roof(*ix).filter(|_| block_of[ix].half > 9.0) {
                let text = cut_to(window, &mut cache, &graph.nodes[*ix as usize].name, false, 240.0);
                let wide = cached_width(window, &mut cache, &text, false);
                if place(at, text, wide, LabelKind::File) {
                    files_shown += 1;
                }
            }
        }
        labels
    }

    /// The colour of one file: its folder, or how far it sits from the files asked about.
    fn color(&self, p: &Palette, graph: &Graph, ix: u32) -> Hsla {
        let node = &graph.nodes[ix as usize];
        let folder = cluster_color(p, &graph.clusters[node.cluster as usize]);
        if self.break_on {
            return match self.break_dist.get(&ix) {
                _ if self.break_seeds.contains(&ix) => p.coral,
                Some(steps) => step_color(p, *steps),
                None => mix(folder, p.bg, 0.72),
            };
        }
        if self.selected.is_some() && Some(ix) != self.selected {
            // Tint the folder colour instead of replacing it, so dependents keep their place in the city.
            return match self.sel_dist.get(&ix) {
                Some(1) => mix(p.accent, folder, 0.3),
                Some(2) => mix(p.accent, folder, 0.55),
                Some(_) => mix(p.accent, folder, 0.72),
                None => mix(folder, p.bg, 0.72),
            };
        }
        folder
    }

    /// Re-reads the open family's transcripts: touches, edits and where agents are.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(graph) = self.graph.clone() else { return };
        let state = self.state.read(cx);
        let moment = state.moment();
        let family = state.family();
        let mut tools = Vec::new();
        let mut names = Vec::new();
        for id in &family {
            let Some(session) = state.store.session(id) else { continue };
            let name = session.info.title.as_deref().or(session.info.agent.as_deref()).unwrap_or("Agent");
            names.push((id.as_ref(), name, session.run.is_live()));
            let messages = state.store.transcript(id).into_iter().flat_map(|transcript| &transcript.messages);
            tools.extend(messages.flat_map(|message| {
                let parts = if let MessageBody::Assistant(body) = &message.body { &body.content[..] } else { &[] };
                parts.iter().filter_map(move |part| {
                    let Part::Tool(tool) = part else { return None };
                    Some(ToolInput { session: id, folder: &session.info.location.directory, agent: name, tool })
                })
            }));
        }
        let activity = collect(&tools, moment, &graph, &self.root);
        let known = std::mem::take(&mut self.agents);
        let mut seen = HashMap::new();
        self.agents = names
            .into_iter()
            .enumerate()
            .filter_map(|(slot, (id, name, live))| {
                let (ix, at) = *activity.last_by_agent.get(id)?;
                if !live && moment - at >= TOUCH_MS {
                    return None;
                }
                let node = &graph.nodes[ix as usize];
                let height = node.radius * SIDE * (self.floors_at(ix) + 1) as f32;
                // Two agents at one file stand side by side.
                let beside = seen.entry(ix).or_insert(0u32);
                let target = v3(node.at.x + *beside as f32 * node.radius, height, node.at.y);
                *beside += 1;
                let at = known.iter().find(|agent| agent.id == id).map_or(target, |agent| agent.at);
                Some(Agent { id: id.to_owned(), name: name.to_owned().into(), slot, at, target })
            })
            .collect();
        self.touches = activity.touches;
        if self.edited != activity.edited {
            self.edited_gen += 1;
        }
        self.edited = activity.edited;
        self.notes = activity.notes;
        if self.break_on {
            self.compute_break();
        }
    }

    fn select(&mut self, ix: Option<u32>, cx: &mut Context<Self>) {
        self.sel_gen += 1;
        self.selected = ix;
        self.path.clear();
        self.sel_list = self.graph.as_ref().zip(ix).map(|(graph, ix)| graph.dependents(ix, 3)).unwrap_or_default();
        self.sel_dist = self.sel_list.iter().copied().collect();
        cx.notify();
    }

    fn set_path(&mut self, a: u32, b: u32, cx: &mut Context<Self>) {
        self.sel_gen += 1;
        self.path = self.graph.as_ref().and_then(|graph| graph.path_between(a, b)).unwrap_or_default();
        cx.notify();
    }

    /// Marks every edited file and what depends on it, by distance.
    fn compute_break(&mut self) {
        self.sel_gen += 1;
        let Some(graph) = self.graph.clone() else { return };
        self.break_seeds = self.edited.clone();
        self.break_seeds.extend(self.worktree.iter().filter_map(|path| file_at(&graph, path, "", &self.root)));
        let seeds: Vec<u32> = self.break_seeds.iter().copied().collect();
        (self.break_counts, self.break_dist) = blast_counts(&graph, &seeds, 3);
    }

    fn toggle_break(&mut self, cx: &mut Context<Self>) {
        self.break_on = !self.break_on;
        self.break_seeds.clear();
        self.break_dist.clear();
        if self.break_on {
            self.select(None, cx);
            self.compute_break();
        }
        cx.notify();
    }

    fn refresh_hits(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        self.hits = self.graph.as_ref().map_or_else(Vec::new, |graph| graph.search(query.trim(), MAX_HITS));
        self.hit_ix = 0;
        cx.notify();
    }

    fn fly_to_hit(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.hits.get(self.hit_ix).copied() else { return };
        self.select(Some(ix), cx);
        self.fitted_to = None;
        let Some(node) = self.graph.as_ref().map(|graph| &graph.nodes[ix as usize]) else { return };
        self.camera.look_at(v3(node.at.x, 0.0, node.at.y));
        self.camera.zoom.target =
            (18.0 / node.radius.max(0.02)).clamp(20.0, 700.0).max(self.camera.zoom.value.min(700.0));
    }

    fn local(&self, at: Point<Pixels>) -> V2 {
        let origin = self.bounds.get().origin;
        v2(f32::from(at.x - origin.x), f32::from(at.y - origin.y))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let turns = Settings::get(cx).effects.three_d && (event.button == MouseButton::Right || event.modifiers.shift);
        self.drag = Some(Drag { from: event.position, last: event.position, moved: false, turns });
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.local(event.position);
        if let Some(drag) = &mut self.drag {
            let far = event.position - drag.from;
            drag.moved |= f32::from(far.x).hypot(f32::from(far.y)) > 4.0;
            if !drag.moved {
                return;
            }
            let by = event.position - std::mem::replace(&mut drag.last, event.position);
            let by = v2(f32::from(by.x), f32::from(by.y));
            if drag.turns {
                self.camera.orbit(by, TILT)
            } else {
                self.camera.pan(by)
            }
            (self.hover, self.fitted_to) = (None, None);
            return cx.notify();
        }
        let hover = pick(&self.scene.blocks, at - self.pan_shift).map(|ix| Hover { at, ix });
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            // A finished drag still needs this frame, to rebuild the shifted
            // or reduced picture in full now the camera has rested.
            Some(drag) if drag.moved => return cx.notify(),
            Some(_) if event.button == MouseButton::Left => {}
            _ => return,
        }
        let hit = pick(&self.scene.blocks, self.local(event.position) - self.pan_shift);
        if event.click_count == 2 && hit.is_none() {
            self.fit_all();
            return cx.notify();
        }
        if event.modifiers.shift
            && let (Some(a), Some(b)) = (self.selected, hit)
            && a != b
        {
            return self.set_path(a, b, cx);
        }
        self.select(hit, cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let m = &ks.modifiers;
        if (m.control || m.platform) && (ks.key == "f" || ks.key_char.as_deref() == Some("f")) {
            return self.open_search(window, cx);
        }
        if ks.key == "escape" {
            if self.search_open {
                return self.close_search(window, cx);
            }
            return self.select(None, cx);
        }
        if !self.search_open && !m.control && !m.alt && !m.platform && ks.key_char.as_deref() == Some("/") {
            return self.open_search(window, cx);
        }
        if self.search_open {
            match ks.key.as_str() {
                "down" if !self.hits.is_empty() => {
                    self.hit_ix = (self.hit_ix + 1).min(self.hits.len() - 1);
                    cx.notify();
                }
                "up" => {
                    self.hit_ix = self.hit_ix.saturating_sub(1);
                    cx.notify();
                }
                _ => {}
            }
        }
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = true;
        self.search_input.read(cx).focus_handle(cx).focus(window, cx);
        self.refresh_hits(cx);
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.hits.clear();
        self.hit_ix = 0;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn search_box(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let graph = self.graph.clone();
        let hits: Vec<AnyElement> = self
            .hits
            .iter()
            .enumerate()
            .map(|(ix, hit)| {
                let active = ix == self.hit_ix;
                let name = graph
                    .as_ref()
                    .and_then(|g| g.nodes.get(*hit as usize))
                    .map_or_else(String::new, |node| node.name.clone());
                let path = graph
                    .as_ref()
                    .and_then(|g| g.nodes.get(*hit as usize))
                    .map_or_else(String::new, |node| node.path.clone());
                div()
                    .id(SharedString::from(format!("map-hit-{hit}")))
                    .px_2()
                    .py_1()
                    .rounded(p.corners.small)
                    .cursor_pointer()
                    .when(active, |row| row.bg(p.lifted))
                    .child(div().text_sm().child(name))
                    .child(div().text_xs().text_color(p.faint).truncate().child(path))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hit_ix = ix;
                        this.fly_to_hit(cx);
                    }))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .occlude()
            .absolute()
            .top_3()
            .left_3()
            .w(px(280.))
            .gap_1()
            .child(
                div()
                    .rounded(p.corners.normal)
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .child(Input::new(&self.search_input)),
            )
            .when(!hits.is_empty(), |box_| {
                box_.child(
                    v_flex()
                        .p_1()
                        .gap_0p5()
                        .rounded(p.corners.normal)
                        .border_1()
                        .border_color(p.line)
                        .bg(p.raised)
                        .children(hits),
                )
            })
    }

    fn names(&self, p: Palette, labels: &[Label]) -> Vec<AnyElement> {
        labels
            .iter()
            .map(move |label| {
                // The backing of a file name is exactly its text plus 5 px a
                // side, centred on the text; a district name has no box.
                let wide = match label.kind {
                    LabelKind::Folder => label.wide,
                    LabelKind::File | LabelKind::Backed => label.wide + 10.0,
                    LabelKind::Agent(_) => label.wide + 11.0,
                };
                let at = label.at + self.pan_shift;
                let place = div().absolute().left(px(at.x - wide * 0.5)).top(px(at.y - 9.0)).w(px(wide));
                let row = h_flex().justify_center().gap_1().text_xs().whitespace_nowrap().text_color(p.muted);
                let row = match label.kind {
                    LabelKind::Folder => row.font_semibold().text_color(p.text),
                    LabelKind::Backed => row
                        .font_semibold()
                        .text_color(p.text)
                        .bg(p.bg.opacity(0.78))
                        .px(px(5.0))
                        .rounded(p.corners.small),
                    LabelKind::File => {
                        row.text_color(p.text).bg(p.bg.opacity(0.62)).px(px(5.0)).rounded(p.corners.small)
                    }
                    LabelKind::Agent(slot) => row
                        .font_semibold()
                        .text_color(p.text)
                        .child(div().size(px(7.)).flex_none().rounded(px(2.)).bg(agent_color(p, slot))),
                };
                place.child(row.child(div().min_w_0().truncate().child(label.text.clone()))).into_any_element()
            })
            .collect()
    }

    fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let effects = Settings::get(cx).effects;
        h_flex()
            .occlude()
            .absolute()
            .right_3()
            .bottom_3()
            .gap_1()
            .child(
                Button::new("map-3d")
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/rotate-3d.svg"))
                    .selected(effects.three_d)
                    .tooltip("3D camera: drag with the right button to turn the map")
                    .on_click(|_, _, cx| Settings::change(cx, |s| s.effects.three_d = !s.effects.three_d)),
            )
            .child(
                Button::new("map-fit")
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/maximize.svg"))
                    .tooltip("Fit the whole map")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fit_all();
                        cx.notify();
                    })),
            )
    }

    fn legend(&self, p: Palette) -> impl IntoElement + use<> {
        let row = |color: Hsla, text: String| {
            h_flex()
                .items_center()
                .gap_1p5()
                .child(div().size(px(8.)).flex_none().rounded(px(2.)).bg(color))
                .child(div().text_xs().child(text))
        };
        let [changed, one, two, three] = self.break_counts;
        v_flex()
            .occlude()
            .absolute()
            .left_3()
            .bottom_3()
            .gap_1()
            .px_2p5()
            .py_2()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .bg(p.raised)
            .child(div().text_xs().font_semibold().child("What can break"))
            .child(row(p.coral, format!("Changed {changed}")))
            .child(row(step_color(&p, 1), format!("1 step {one}")))
            .child(row(step_color(&p, 2), format!("2 steps {two}")))
            .child(row(step_color(&p, 3), format!("3 steps {three}")))
    }

    fn card(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let graph = self.graph.as_ref()?;
        let ix = self.selected?;
        let node = graph.nodes.get(ix as usize)?;
        let moment = self.state.read(cx).moment();
        let direct = self.sel_list.iter().filter(|(_, d)| *d == 1).count();
        let total = self.sel_list.len();
        let activity = self.notes.get(&ix).map_or_else(
            || "No agent has touched this file in the open session.".to_owned(),
            |note| format!("{} {} · {}", note.who, note.what, words::duration((moment - note.at).max(0.0))),
        );
        let mut column = v_flex()
            .occlude()
            .absolute()
            .top_3()
            .right_3()
            .w(px(300.))
            .max_w(px(320.))
            .gap_2()
            .p_3()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_base().font_semibold().truncate().child(node.name.clone()))
                            .child(div().text_xs().text_color(p.faint).truncate().child(node.path.clone())),
                    )
                    .child(
                        Button::new("map-card-close")
                            .ghost()
                            .small()
                            .label("Close")
                            .on_click(cx.listener(|this, _, _, cx| this.select(None, cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .child(format!("{} symbols", self.symbols.get(ix as usize).copied().unwrap_or(0))),
                    )
                    .child(div().text_sm().child(format!("Used by {direct} files")))
                    .child(div().text_xs().text_color(p.muted).child(format!("{total} within 3 steps"))),
            )
            .child(div().text_xs().text_color(p.muted).child(activity.clone()));
        if !self.path.is_empty() {
            column = column.child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().font_semibold().child("Path"))
                    .child(div().text_xs().text_color(p.muted).child(path_text(graph, &self.path))),
            );
        }
        if !self.sel_list.is_empty() {
            let mut rows = v_flex().gap_0p5().child(div().text_xs().font_semibold().child("Closest dependents"));
            for (dep, dist) in self.sel_list.iter().take(6) {
                let Some(dep_node) = graph.nodes.get(*dep as usize) else { continue };
                let dep_ix = *dep;
                let label = format!("{} · {} {}", dep_node.name, dist, if *dist == 1 { "step" } else { "steps" });
                rows = rows.child(
                    Button::new(SharedString::from(format!("map-dep-{dep_ix}")))
                        .ghost()
                        .small()
                        .w_full()
                        .accessibility_label(label.clone())
                        // A label of its own would be centred.
                        .child(div().w_full().child(label))
                        .tooltip(dep_node.path.clone())
                        .on_click(cx.listener(move |this, _, _, cx| this.select(Some(dep_ix), cx))),
                );
            }
            if total > 6 {
                rows = rows.child(div().text_xs().text_color(p.faint).child(format!("and {} more", total - 6)));
            }
            column = column.child(rows);
        }
        let whole = paths::resolve(&node.path, &self.root);
        let ask_path = paths::within(&whole, &self.state.read(cx).directory).unwrap_or_else(|| whole.clone());
        let open_path = whole.replace('/', std::path::MAIN_SEPARATOR_STR);
        column = column.child(
            h_flex()
                .gap_1()
                .child(Button::new("map-ask").small().label("Ask about this file").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let path = ask_path.clone();
                        this.state.update(cx, |state, cx| state.ask(&path, cx));
                    },
                )))
                .child(Button::new("map-open").ghost().small().label("Open in editor").on_click(move |_, _, cx| {
                    cx.open_with_system(Path::new(&open_path));
                })),
        );
        Some(column)
    }

    fn status_panel(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let panel = |title: &'static str, body: AnyElement| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    v_flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py_3()
                        .rounded(p.corners.large)
                        .border_1()
                        .border_color(p.line)
                        .bg(p.raised)
                        .child(div().text_base().font_semibold().child(title))
                        .child(body),
                )
                .into_any_element()
        };
        match &self.load {
            Load::Loading | Load::Idle if self.graph.is_none() => Some(panel(
                "Loading the code map",
                v_flex()
                    .gap_3()
                    .child(div().text_sm().text_color(p.muted).child("Reading the files and their imports."))
                    .child(crate::views::progress::bar(p, "map-loading", cx))
                    .into_any_element(),
            )),
            Load::Empty => {
                let body = v_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().text_color(p.muted).child("There is no code map for this folder yet."))
                    .child(
                        Button::new("map-build")
                            .primary()
                            .small()
                            .label("Build the map")
                            .on_click(cx.listener(|this, _, _, cx| this.start_fetch(cx, true))),
                    );
                Some(panel("No code map yet", body.into_any_element()))
            }
            Load::Failed(reason) => {
                let body = v_flex()
                    .items_center()
                    .gap_2()
                    .child(div().max_w(px(360.)).text_sm().text_color(p.muted).child(reason.clone()))
                    .child(
                        Button::new("map-retry")
                            .small()
                            .label("Try again")
                            .on_click(cx.listener(|this, _, _, cx| this.start_fetch(cx, false))),
                    );
                Some(panel("The code map could not be loaded", body.into_any_element()))
            }
            _ => None,
        }
    }
}

impl Render for CodeMap {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step(window, cx);
        let p = Palette::of(cx);
        let (paths, scene_shapes, overlay_shapes, known, this, shift) = (
            self.scene.paths.clone(),
            self.scene.shapes.clone(),
            self.overlay.clone(),
            self.bounds.clone(),
            cx.entity(),
            self.pan_shift,
        );
        let scene = canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            move |bounds, _, window, _| {
                if shift.x == 0.0 && shift.y == 0.0 {
                    let shapes = Shapes::from_paths(bounds, p, paths.clone());
                    shapes.paint(window);
                } else {
                    // A pan: repaint the built shapes shifted, no scene rebuild.
                    let mut shapes = Shapes::new(bounds, p).shifted(shift);
                    city::paint(&scene_shapes, &mut shapes);
                    shapes.paint(window);
                }
            },
        )
        .absolute()
        .size_full();
        let overlay_canvas = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let mut shapes = Shapes::new(bounds, p).shifted(shift);
                city::paint(&overlay_shapes.shapes, &mut shapes);
                shapes.paint(window);
            },
        )
        .absolute()
        .size_full();

        let hover_card = self.hover.as_ref().and_then(|hover| {
            let graph = self.graph.as_ref()?;
            let node = graph.nodes.get(hover.ix as usize)?;
            let text = format!("{} · used by {} files", node.name, node.degree_in);
            Some(
                div()
                    .absolute()
                    .left(px((hover.at.x + 14.0).min((self.camera.viewport.x - 260.0).max(0.0))))
                    .top(px((hover.at.y + 16.0).min((self.camera.viewport.y - 36.0).max(0.0))))
                    .max_w(px(320.))
                    .px_2()
                    .py_1()
                    .rounded(p.corners.small)
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.lifted)
                    .text_xs()
                    .child(text)
                    .child(div().text_color(p.faint).truncate().child(node.path.clone())),
            )
        });

        let search_button = Button::new("map-search")
            .ghost()
            .small()
            .label("Search")
            .tooltip("Search files (Ctrl+F or /)")
            .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)));

        let break_button = Button::new("map-break")
            .ghost()
            .small()
            .label("What can break")
            .selected(self.break_on)
            .tooltip("Mark changed files and everything that depends on them")
            .on_click(cx.listener(|this, _, _, cx| this.toggle_break(cx)));

        let top_left = h_flex()
            .occlude()
            .absolute()
            .top_3()
            .left_3()
            .gap_1()
            .bg(p.lifted)
            .px_1()
            .py_1()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .child(search_button)
            .child(break_button);

        let path_chip = (!self.path.is_empty()).then(|| {
            let Some(graph) = self.graph.as_ref() else { return div() };
            let text = path_text(graph, &self.path);
            div().absolute().bottom_3().left_0().right_0().flex().justify_center().child(
                div()
                    .occlude()
                    .max_w(px(640.))
                    .px_2p5()
                    .py_1()
                    .rounded(p.corners.normal)
                    .border_1()
                    .border_color(p.line)
                    .bg(p.raised)
                    .text_xs()
                    .truncate()
                    .child(text),
            )
        });

        div()
            .id("code-map")
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let by = f32::from(event.delta.pixel_delta(px(20.)).y);
                this.camera.zoom_at(this.local(event.position), (by * 0.004).exp(), ZOOM);
                this.fitted_to = None;
                cx.notify();
            }))
            .child(scene)
            .child(overlay_canvas)
            .children(self.names(p, &self.scene.labels))
            .children(self.names(p, &self.overlay.labels))
            .when(self.search_open, |root| root.child(self.search_box(p, cx)))
            .when(!self.search_open, |root| root.child(top_left))
            .children(hover_card)
            .children(path_chip)
            .children(self.break_on.then(|| self.legend(p)))
            .children(self.card(p, cx))
            .children(self.status_panel(p, cx))
            .child(self.controls(cx))
    }
}

enum Fetch {
    Empty,
    Failed(String),
}

/// Reads files, symbols and symbol edges from the service. An empty folder
/// of files, or a service that answers status but has no graph yet, both
/// mean there is nothing to show until the user builds the map.
async fn fetch_inputs(api: &Api, dir: &str, build: bool, cx: &AsyncApp) -> Result<Inputs, Fetch> {
    if build {
        api.graph_build(dir).await.map_err(|error| Fetch::Failed(error.to_string()))?;
        built(api, dir, cx).await?;
    }
    let mut files = match api.graph_files(dir).await {
        Ok(files) => files,
        Err(error) => {
            let reached = api.graph_status(dir).await.is_ok();
            return Err(if reached { Fetch::Empty } else { Fetch::Failed(error.to_string()) });
        }
    };
    if files.is_empty() && !build {
        // The service builds a new folder's graph by itself, so it may be at work already.
        built(api, dir, cx).await.map_err(|_| Fetch::Empty)?;
        files = api.graph_files(dir).await.unwrap_or_default();
    }
    if files.is_empty() {
        return Err(Fetch::Empty);
    }
    let nodes = api.graph_nodes(dir, usize::MAX).await.unwrap_or_default();
    let edges = api.graph_edges(dir, usize::MAX).await.unwrap_or_default();
    let dir = dir.to_owned();
    Ok(cx.background_executor().spawn(async move { inputs_from(&dir, files, nodes, edges) }).await)
}

/// Waits until the service is done building; it answers a build request before it starts.
async fn built(api: &Api, dir: &str, cx: &AsyncApp) -> Result<(), Fetch> {
    loop {
        let status = api.graph_status(dir).await.map_err(|error| Fetch::Failed(error.to_string()))?;
        if let Some(outcome) = build_outcome(&status) {
            return outcome.map_err(Fetch::Failed);
        }
        cx.background_executor().timer(BUILD_POLL).await;
    }
}

/// How the last build ended, or None while it runs.
fn build_outcome(status: &serde_json::Value) -> Option<Result<(), String>> {
    let build = &status["build"];
    match build["status"].as_str() {
        Some("running") => None,
        Some("failed") => Some(Err(build["error"].as_str().unwrap_or("The build failed.").to_owned())),
        _ => Some(Ok(())),
    }
}

/// Turns wire rows into layout inputs. Symbol edges between the same pair
/// of files merge into one weighted edge, and each file counts its symbols.
fn inputs_from(directory: &str, files: Vec<GraphFile>, nodes: Vec<GraphNode>, edges: Vec<GraphEdge>) -> Inputs {
    let mut file_ix: HashMap<&str, u32> = HashMap::new();
    let mut symbols = vec![0u32; files.len()];
    for (ix, file) in files.iter().enumerate() {
        file_ix.insert(file.id.as_str(), ix as u32);
    }
    let mut node_file: HashMap<&str, u32> = HashMap::new();
    for node in &nodes {
        if let Some(ix) = file_ix.get(node.file.as_str()) {
            symbols[*ix as usize] += 1;
            node_file.insert(node.id.as_str(), *ix);
        }
    }
    let mut merged: HashMap<(u32, u32), f32> = HashMap::new();
    for edge in &edges {
        let (Some(from), Some(to)) = (node_file.get(edge.from.as_str()), node_file.get(edge.to.as_str())) else {
            continue;
        };
        if from == to {
            continue;
        }
        *merged.entry((*from, *to)).or_default() += 1.0;
    }
    let root = paths::root_of(directory, files.iter().map(|file| file.path.as_str()));
    Inputs {
        files: files
            .iter()
            .enumerate()
            .map(|(ix, file)| FileInput {
                path: paths::within(&file.path, &root).unwrap_or_else(|| file.path.clone()),
                language: file.language.clone(),
                symbols: symbols[ix],
                size: file.size.unwrap_or(0.0) as f32,
            })
            .collect(),
        edges: merged.into_iter().map(|((from, to), weight)| EdgeInput { from, to, weight: weight.max(1.0) }).collect(),
        symbols,
        root,
    }
}

/// Symbol counts by graph node index, found through the graph's own paths.
fn arrange_symbols(graph: &Graph, paths: &[String], symbols: &[u32]) -> Vec<u32> {
    let mut arranged = vec![0u32; graph.nodes.len()];
    for (ix, path) in paths.iter().enumerate() {
        let node = graph.index_of(path).unwrap_or(ix as u32) as usize;
        if node < arranged.len() {
            arranged[node] = symbols.get(ix).copied().unwrap_or(0);
        }
    }
    arranged
}

/// One tool call in the open family, with the agent who made it.
struct ToolInput<'a> {
    session: &'a str,
    /// The folder the agent works in, which its short paths start from.
    folder: &'a str,
    agent: &'a str,
    tool: &'a ToolPart,
}

struct Activity {
    touches: Vec<Touch>,
    edited: HashSet<u32>,
    notes: HashMap<u32, Note>,
    last_by_agent: HashMap<String, (u32, Millis)>,
}

/// Folds tool calls into touches, edits, per-file notes and each agent's
/// last file. Only reads and edits name a file. Nothing past `moment` counts.
fn collect(inputs: &[ToolInput<'_>], moment: Millis, graph: &Graph, root: &str) -> Activity {
    let mut activity =
        Activity { touches: Vec::new(), edited: HashSet::new(), notes: HashMap::new(), last_by_agent: HashMap::new() };
    for input in inputs {
        let kind = ToolKind::of(&input.tool.name);
        if !matches!(kind, ToolKind::Read | ToolKind::Edit) {
            continue;
        }
        let created = input.tool.time.created;
        if created > moment {
            continue;
        }
        let finished = input.tool.time.completed.or(input.tool.time.ran).unwrap_or(created);
        let at = if finished <= moment { finished } else { created };
        let mut last = None;
        for node in tool_files(input.tool).iter().filter_map(|path| file_at(graph, path, input.folder, root)) {
            activity.touches.push(Touch { node, kind, at });
            if kind == ToolKind::Edit && !matches!(input.tool.state, ToolState::Error { .. }) {
                activity.edited.insert(node);
            }
            let fresher = activity.notes.get(&node).is_none_or(|note| at >= note.at);
            if fresher {
                activity.notes.insert(node, Note { who: input.agent.to_owned(), what: words::action(input.tool), at });
            }
            last = Some(node);
        }
        let Some(node) = last else { continue };
        let later = activity.last_by_agent.get(input.session).is_none_or(|&(_, seen)| at >= seen);
        if later {
            activity.last_by_agent.insert(input.session.to_owned(), (node, at));
        }
    }
    // Agents take turns on a file; what was done last is what shows.
    activity.touches.sort_by(|a, b| a.at.total_cmp(&b.at));
    activity
}

/// The files a tool call works on, from its input or its metadata. A patch lists its files only once it is applied.
fn tool_files(tool: &ToolPart) -> Vec<String> {
    let line = |value: &serde_json::Value| {
        let text = value.as_str()?.trim().lines().next()?;
        (!text.is_empty()).then(|| text.to_owned())
    };
    let keys = ["path", "filePath", "file_path", "file"];
    for value in [tool.state.input(), tool.state.metadata()].into_iter().flatten() {
        if let Some(path) = keys.iter().find_map(|key| value.get(*key).and_then(line)) {
            return vec![path];
        }
        let files = value.get("files").and_then(|files| files.as_array()).into_iter().flatten();
        let files: Vec<String> = files.filter_map(|file| line(file.get("file").unwrap_or(file))).collect();
        if !files.is_empty() {
            return files;
        }
    }
    Vec::new()
}

/// The file at a path as an agent in `folder` wrote it, on a map of `root`.
/// An agent in its own worktree touches the same file as one in the project.
fn file_at(graph: &Graph, path: &str, folder: &str, root: &str) -> Option<u32> {
    let folder = if folder.is_empty() { root } else { folder };
    let path = paths::resolve(path, folder);
    let name = paths::within(&path, root).or_else(|| paths::within(&path, folder))?;
    let ix = graph.index_of(&name)?;
    graph.nodes[ix as usize].path.replace('\\', "/").eq_ignore_ascii_case(&name).then_some(ix)
}

/// Files `seeds` can break, counted by hop distance: changed, 1, 2, 3 steps.
fn blast_counts(graph: &Graph, seeds: &[u32], hops: u8) -> ([usize; 4], HashMap<u32, u8>) {
    let seed_set: HashSet<u32> = seeds.iter().copied().collect();
    let mut dist: HashMap<u32, u8> = HashMap::new();
    for seed in seeds {
        for (node, steps) in graph.dependents(*seed, hops) {
            if seed_set.contains(&node) {
                continue;
            }
            let entry = dist.entry(node).or_insert(steps);
            *entry = (*entry).min(steps);
        }
    }
    let mut counts = [seeds.len(), 0, 0, 0];
    for steps in dist.values() {
        match steps {
            1 => counts[1] += 1,
            2 => counts[2] += 1,
            _ => counts[3] += 1,
        }
    }
    (counts, dist)
}

/// The step an arc may leave from, for an edge from a file `from` steps out to one `to` steps out.
/// A picked file shows only its direct dependents; "What can break" follows the chain further.
fn arc_step(from: u8, to: u8, chain: bool) -> Option<u8> {
    (from == to + 1 && (chain || from == 1)).then_some(from)
}

/// The folder plates, far to near. They never overlap on the ground, but the rim of one hangs down behind the next.
///
/// One plate lies behind another when an axis separates them on the ground and
/// it sits on the far side of that axis. Centre depth alone can put a large
/// plate behind a small neighbour it actually stands in front of, so the order
/// follows those separations, with centre depth only where plates overlap or
/// no separation decides.
fn plates<'a>(graph: &'a Graph, camera: &Camera) -> Vec<&'a Cluster> {
    let clusters = &graph.clusters;
    let rect = |cluster: &Cluster| {
        (
            v2(cluster.center.x - cluster.half.x, cluster.center.y - cluster.half.y),
            v2(cluster.center.x + cluster.half.x, cluster.center.y + cluster.half.y),
        )
    };
    let away = |cluster: &Cluster| camera.depth(v3(cluster.center.x, 0.0, cluster.center.y));
    let here = camera.depth(v3(0.0, 0.0, 0.0));
    let far_x = camera.depth(v3(1.0, 0.0, 0.0)) - here;
    let far_y = camera.depth(v3(0.0, 0.0, 1.0)) - here;
    // `before[i][j]` when plate i must be painted before plate j.
    let count = clusters.len();
    let mut before = vec![vec![false; count]; count];
    for (i, a) in clusters.iter().enumerate() {
        let (a_low, a_high) = rect(a);
        for (j, b) in clusters.iter().enumerate() {
            if i == j {
                continue;
            }
            let (b_low, b_high) = rect(b);
            let separated_x = a_high.x <= b_low.x || b_high.x <= a_low.x;
            let separated_y = a_high.y <= b_low.y || b_high.y <= a_low.y;
            let overlap_x = a_low.x < b_high.x && b_low.x < a_high.x;
            let overlap_y = a_low.y < b_high.y && b_low.y < a_high.y;
            before[i][j] = if separated_x && overlap_y {
                (far_x > 0.0 && a_low.x >= b_high.x) || (far_x < 0.0 && a_high.x <= b_low.x)
            } else if separated_y && overlap_x {
                (far_y > 0.0 && a_low.y >= b_high.y) || (far_y < 0.0 && a_high.y <= b_low.y)
            } else {
                false
            };
        }
    }
    let mut remaining = vec![true; count];
    let mut order: Vec<&Cluster> = Vec::with_capacity(count);
    // How many plates are still to paint before each plate.
    let mut left_before = vec![0usize; count];
    for row in &before {
        for (j, edge) in row.iter().enumerate() {
            left_before[j] += usize::from(*edge);
        }
    }
    for _ in 0..count {
        let pick = (0..count)
            .filter(|ix| remaining[*ix] && left_before[*ix] == 0)
            .max_by(|a, b| away(&clusters[*a]).total_cmp(&away(&clusters[*b])))
            .or_else(|| {
                (0..count)
                    .filter(|ix| remaining[*ix])
                    .max_by(|a, b| away(&clusters[*a]).total_cmp(&away(&clusters[*b])))
            });
        let Some(pick) = pick else { break };
        remaining[pick] = false;
        order.push(&clusters[pick]);
        for j in 0..count {
            if before[pick][j] {
                left_before[j] = left_before[j].saturating_sub(1);
            }
        }
    }
    order
}

/// Puts shapes painted in order into colour batches that paint the same picture.
///
/// A coarse screen grid remembers the last batch to touch each cell. A shape may
/// only join a batch from the highest batch among the cells of its bounding box
/// onward (that batch only when it already has this shape's colour), so nothing
/// it covers can be painted after it. Shapes outside the view are dropped.
fn batch_shapes(shapes: Vec<Shape>, view_low: V2, view_high: V2) -> Vec<Vec<Shape>> {
    const CELL: f32 = 8.0;
    let cols = (((view_high.x - view_low.x).max(1.0) / CELL).ceil() as i32).max(1);
    let rows = (((view_high.y - view_low.y).max(1.0) / CELL).ceil() as i32).max(1);
    let mut touched = vec![-1i32; (cols * rows) as usize];
    let mut batches: Vec<Vec<Shape>> = Vec::new();
    let mut colours: Vec<u64> = Vec::new();
    let cell_x = |at: f32| (((at - view_low.x) / CELL).floor() as i32).clamp(0, cols - 1);
    let cell_y = |at: f32| (((at - view_low.y) / CELL).floor() as i32).clamp(0, rows - 1);
    for shape in shapes {
        let (low, high, colour) = match shape {
            Shape::Face(corners, colour) => {
                let low = corners.iter().fold(v2(f32::MAX, f32::MAX), |low, at| v2(low.x.min(at.x), low.y.min(at.y)));
                let high =
                    corners.iter().fold(v2(f32::MIN, f32::MIN), |high, at| v2(high.x.max(at.x), high.y.max(at.y)));
                (low, high, colour)
            }
            Shape::Line(from, to, width, colour) => {
                let pad = width * 0.5;
                (
                    v2(from.x.min(to.x) - pad, from.y.min(to.y) - pad),
                    v2(from.x.max(to.x) + pad, from.y.max(to.y) + pad),
                    colour,
                )
            }
        };
        if high.x < view_low.x || high.y < view_low.y || low.x > view_high.x || low.y > view_high.y {
            continue;
        }
        let (x0, x1) = (cell_x(low.x), cell_x(high.x));
        let (y0, y1) = (cell_y(low.y), cell_y(high.y));
        let key = colour_key(colour);
        let mut lowest = -1i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                lowest = lowest.max(touched[(y * cols + x) as usize]);
            }
        }
        let start = if lowest >= 0 && colours[lowest as usize] == key { lowest } else { lowest + 1 };
        let batch = (start as usize..batches.len()).find(|batch| colours[*batch] == key).unwrap_or_else(|| {
            colours.push(key);
            batches.push(Vec::new());
            batches.len() - 1
        });
        batches[batch].push(shape);
        for y in y0..=y1 {
            for x in x0..=x1 {
                touched[(y * cols + x) as usize] = batch as i32;
            }
        }
    }
    batches
}

/// Colour identity from the floats themselves, as in `paint::Shapes::run`.
fn colour_key(colour: Hsla) -> u64 {
    colour.h.to_bits() as u64
        ^ (colour.s.to_bits() as u64).rotate_left(8)
        ^ (colour.l.to_bits() as u64).rotate_left(16)
        ^ (colour.a.to_bits() as u64).rotate_left(24)
}

/// Where a district's name sits: inside its own plate, on the free strip at
/// its near edge. None when the plate has no room for the words yet.
fn district_anchor(camera: &Camera, city: &City, cluster: &Cluster, text_w: f32) -> Option<V2> {
    let low = v2(cluster.center.x - cluster.half.x, cluster.center.y - cluster.half.y);
    let high = v2(cluster.center.x + cluster.half.x, cluster.center.y + cluster.half.y);
    let corners = [
        city.at(v2(low.x, low.y), 0.0),
        city.at(v2(high.x, low.y), 0.0),
        city.at(v2(high.x, high.y), 0.0),
        city.at(v2(low.x, high.y), 0.0),
    ];
    let (mut min_x, mut max_x) = (f32::MAX, f32::MIN);
    for corner in corners {
        min_x = min_x.min(corner.x);
        max_x = max_x.max(corner.x);
    }
    if max_x - min_x < text_w + 8.0 {
        return None;
    }
    let mut by_y = corners;
    by_y.sort_by(|a, b| b.y.total_cmp(&a.y));
    let near_mid = (by_y[0] + by_y[1]) * 0.5;
    let far_mid = (by_y[2] + by_y[3]) * 0.5;
    // The name sits in the free strip at the near edge: just inside it, by
    // about the height of the text. A plate too shallow on screen has no strip.
    let inward = far_mid - near_mid;
    let depth = inward.length();
    if depth < 24.0 {
        return None;
    }
    let anchor = near_mid + inward * (9.0 / depth);
    let ground = camera.ground(anchor);
    if ground.x < low.x + 0.05 || ground.x > high.x - 0.05 || ground.z < low.y + 0.05 || ground.z > high.y - 0.05 {
        return None;
    }
    Some(anchor)
}

/// Whether a name centred at `at`, `wide` pixels across, would sit on a block.
/// A block is its foot to roof span thickened by its half diagonal.
fn over_blocks(at: V2, wide: f32, blocks: &[&Block]) -> bool {
    blocks.iter().any(|block| {
        let reach = block.half * 1.42;
        [block.foot, (block.foot + block.roof) * 0.5, block.roof].iter().any(|point| {
            let dx = ((point.x - at.x).abs() - wide * 0.5).max(0.0);
            let dy = ((point.y - at.y).abs() - 6.5).max(0.0);
            v2(dx, dy).length() < reach
        })
    })
}

/// The file under a point: the nearest block it is on, else the closest one within a few pixels.
fn pick(blocks: &[Block], at: V2) -> Option<u32> {
    let on = |block: &&Block| block.faces.iter().any(|face| city::inside(face, at));
    let away = |block: &&Block| block.foot.distance(at).min(block.roof.distance(at));
    let close = || {
        let near = blocks.iter().filter(|block| away(block) < 8.0);
        near.min_by(|a, b| away(a).total_cmp(&away(b)))
    };
    blocks.iter().rev().find(on).or_else(close).map(|block| block.ix)
}

/// "session.ts -> tokens.ts -> passkey-routes.ts"
fn path_text(graph: &Graph, path: &[u32]) -> String {
    path.iter()
        .filter_map(|ix| graph.nodes.get(*ix as usize))
        .map(|node| node.name.clone())
        .collect::<Vec<_>>()
        .join(" -> ")
}

/// The quiet colour of a folder, the same after every reload. Full colours are for what agents do.
/// The flat city's width-to-height ratio, worked out so the city seen at the
/// resting angle fills a wide window: projected width is cos(yaw)*w +
/// sin(yaw)*h, projected height is sin(pitch) times the other pairing.
fn city_aspect() -> f32 {
    let (sy, cy) = YAW.sin_cos();
    let sp = PITCH.sin();
    let target = 1.08f32;
    ((target * sp * cy - sy) / (cy - target * sp * sy)).clamp(0.45, 1.8)
}

/// A district's flat colour, taken straight from the palette. No grey mix:
/// the city has to read at a glance, in either theme. Flat districts use the
/// hue they were handed in packing order, so neighbours never match.
fn cluster_color(p: &Palette, cluster: &Cluster) -> Hsla {
    let hues = [p.leaf, p.sky, p.violet, p.amber, p.bark, p.moss, p.accent, p.coral];
    if cluster.flat { hues[(cluster.hue % 8) as usize] } else { group_color(p, &cluster.path) }
}

fn group_color(p: &Palette, folder: &str) -> Hsla {
    let hues = [p.leaf, p.sky, p.violet, p.amber, p.bark, p.moss, p.accent, p.coral];
    let pick = Rng::from_text(folder).unit() * hues.len() as f32;
    hues[pick as usize % hues.len()]
}

fn agent_color(p: Palette, slot: usize) -> Hsla {
    match slot % 8 {
        0 => p.lime,
        1 => p.sky,
        2 => p.violet,
        3 => p.amber,
        4 => p.leaf,
        5 => p.coral,
        6 => p.accent,
        _ => p.moss,
    }
}

/// Floors by rank in the whole city: the busiest 1% get 7, the next 4% get 5,
/// the next 10% get 3, the next 25% get 2 and the rest 1, so skylines read at rest.
fn rank_floors(graph: &Graph) -> Vec<u32> {
    let n = graph.nodes.len();
    let mut order: Vec<u32> = (0..n as u32).collect();
    order.sort_unstable_by(|a, b| {
        graph.nodes[*b as usize].degree_in.cmp(&graph.nodes[*a as usize].degree_in).then_with(|| a.cmp(b))
    });
    let bands = [(0.01f32, 7u32), (0.05, 5), (0.15, 3), (0.40, 2)];
    let mut floors = vec![1u32; n];
    for (rank, ix) in order.iter().enumerate() {
        let share = (rank + 1) as f32 / n.max(1) as f32;
        floors[*ix as usize] = bands.iter().find(|(up_to, _)| share <= *up_to).map_or(1, |(_, f)| *f);
    }
    floors
}

/// How far a file is from a change.
fn step_color(p: &Palette, steps: u8) -> Hsla {
    match steps {
        1 => p.amber,
        2 => p.sky,
        _ => mix(p.sky, p.bg, 0.35),
    }
}

/// About how wide a name is on screen, in pixels. A longer one is cut short.
/// Only a fallback now: drawn names are measured with the text system.
#[cfg(test)]
fn width(text: &str) -> f32 {
    (text.chars().count() as f32 * 7.6).min(240.0)
}

/// How wide a name is drawn, measured with the text system at the size names
/// use, instead of guessed from the character count.
fn text_width(window: &Window, text: &str, semibold: bool) -> f32 {
    let mut font = window.text_style().font();
    if semibold {
        font.weight = gpui_kit::FontWeight::SEMIBOLD;
    }
    let run = gpui_kit::TextRun {
        len: text.len(),
        font,
        color: gpui_kit::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = window.rem_size() * 0.75;
    f32::from(window.text_system().shape_line(text.into(), size, &[run], None).width)
}

fn cached_width(window: &Window, cache: &mut HashMap<(String, bool), f32>, text: &str, semibold: bool) -> f32 {
    *cache.entry((text.to_owned(), semibold)).or_insert_with(|| text_width(window, text, semibold))
}

/// Cuts a name at a character boundary until the text system draws it within
/// `max` pixels, with an ellipsis. Names are short, so the loop is brief.
fn cut_to(window: &Window, cache: &mut HashMap<(String, bool), f32>, text: &str, semibold: bool, max: f32) -> String {
    if cached_width(window, cache, text, semibold) <= max {
        return text.to_owned();
    }
    let mut cut = text.to_owned();
    while cut.chars().count() > 1 && cached_width(window, cache, &format!("{cut}…"), semibold) > max {
        cut.pop();
    }
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use banyan_client::PartTime;
    use banyan_scene::graph::{EdgeInput, FileInput, Graph};

    fn small_graph() -> Graph {
        let file =
            |path: &str| FileInput { path: path.to_owned(), language: "TypeScript".into(), symbols: 3, size: 10.0 };
        Graph::layout(
            vec![
                file("src/auth/session.ts"),
                file("src/auth/tokens.ts"),
                file("src/auth/passkey-routes.ts"),
                file("src/payments/invoices.ts"),
            ],
            vec![
                EdgeInput { from: 0, to: 1, weight: 1.0 },
                EdgeInput { from: 2, to: 0, weight: 1.0 },
                EdgeInput { from: 3, to: 0, weight: 1.0 },
            ],
            2,
        )
    }

    #[test]
    fn hover_changes_the_overlay_key_but_never_the_scene_key() {
        // The scene key has no hover or moment in it, so moving the pointer
        // (or the clock) can only ever rebuild the cheap overlay.
        let cam = [1u32, 2, 3, 4, 5, 6, 7, 8];
        let view = view_key(cam, 99);
        let base = scene_key_of(3, view, Some(4), 2, None, 1, true);
        let again = scene_key_of(3, view, Some(4), 2, None, 1, true);
        assert_eq!(base, again);
        assert_ne!(base, scene_key_of(3, view_key([9, 2, 3, 4, 5, 6, 7, 8], 99), Some(4), 2, None, 1, true));
        assert_ne!(base, scene_key_of(4, view, Some(4), 2, None, 1, true));
        assert_ne!(base, scene_key_of(3, view, Some(5), 2, None, 1, true));
        assert_ne!(scene_view(cam, 99, false), scene_view(cam, 99, true));

        let idle = overlay_key_of(3, cam, 99, None, 7, 0);
        let hovering = overlay_key_of(3, cam, 99, Some((4, 10, 20)), 7, 0);
        let fading = overlay_key_of(3, cam, 99, None, 7, 42);
        assert_ne!(idle, hovering);
        assert_ne!(idle, fading);
        assert_eq!(idle, overlay_key_of(3, cam, 99, None, 7, 0));
    }

    #[test]
    fn a_click_picks_the_block_that_shows_there() {
        let spots = [(0u32, v2(0.0, 0.0), 1.0, 1), (1, v2(2.4, 0.3), 1.0, 5), (2, v2(1.0, 2.6), 0.5, 2)];
        for (yaw, pitch) in (0..12).flat_map(|turn| [0.35, 0.78, 1.45].map(|pitch| (turn as f32 * 0.55, pitch))) {
            let mut camera = Camera::new(v3(1.0, 0.0, 1.0), 40.0);
            camera.viewport = v2(800.0, 600.0);
            camera.yaw.snap(yaw);
            camera.pitch.snap(pitch);
            let mut city = City::new(&camera);
            let mut order = spots;
            let depth = |at: V2| camera.depth(v3(at.x, 0.0, at.y));
            order.sort_by(|a, b| depth(b.1).total_cmp(&depth(a.1)));
            let (mut blocks, mut painted) = (Vec::new(), Vec::new());
            for (ix, middle, half, floors) in order {
                let height = half * 2.0 * floors as f32;
                let from = city.shapes.len();
                city.tower(middle, half, 0.0, &vec![gpui_kit::white(); floors]);
                painted.extend(city.shapes[from..].iter().map(|shape| (ix, shape)).filter_map(|(ix, shape)| {
                    let Shape::Face(corners, _) = shape else { return None };
                    Some((ix, *corners))
                }));
                let (foot, roof) = (city.at(middle, 0.0), city.at(middle, height));
                let faces = city.faces_at(middle, half, 0.0, height);
                blocks.push(Block { ix, foot, roof, half: half * 40.0, faces });
            }
            for at in (0..80 * 60).map(|ix| v2((ix % 80) as f32 * 10.0 + 0.3, (ix / 80) as f32 * 10.0 + 0.3)) {
                let shown = painted.iter().rev().find(|(_, face)| city::inside(face, at)).map(|(ix, _)| *ix);
                if shown.is_some() {
                    assert_eq!(pick(&blocks, at), shown, "at {at:?}, turned {yaw}, tilted {pitch}");
                }
            }
        }
    }

    #[test]
    fn batching_keeps_the_top_colour_at_every_point() {
        // A fixed seed, so the boxes, colours and cameras are the same every run.
        let mut seed = 0x9e37_79b9u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let unit = |next: &mut dyn FnMut() -> u32| next() as f32 / u32::MAX as f32;
        let colours: Vec<Hsla> =
            (0..8).map(|ix| Hsla { h: ix as f32 * 0.13, s: 0.72, l: 0.38 + ix as f32 * 0.05, a: 1.0 }).collect();
        let top = |shapes: &[Shape], at: V2| {
            shapes.iter().rev().find_map(|shape| match shape {
                Shape::Face(corners, colour) => city::inside(corners, at).then_some(*colour),
                Shape::Line(from, to, width, colour) => {
                    let side = (*to - *from).perp().normalized() * (*width * 0.5);
                    city::inside(&[*from + side, *to + side, *to - side, *from - side], at).then_some(*colour)
                }
            })
        };
        for (yaw, pitch) in [(0.27f32, 0.78f32), (1.2, 0.35), (2.9, 1.1), (4.4, 0.6), (5.8, 1.4), (0.9, 0.9)] {
            let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 40.0);
            camera.viewport = v2(800.0, 600.0);
            camera.yaw.snap(yaw);
            camera.pitch.snap(pitch);
            let mut city = City::new(&camera);
            for i in 0..220 {
                let middle = v2((unit(&mut next) - 0.5) * 36.0, (unit(&mut next) - 0.5) * 36.0);
                let half = 0.4 + unit(&mut next) * 2.2;
                let colour = colours[(next() % colours.len() as u32) as usize];
                let floors = 1 + (next() % 3) as usize;
                city.tower(middle, half, 0.0, &vec![colour; floors]);
                if i % 3 == 0 {
                    city.outline(middle, half + 0.15, 1.5, colours[(next() % colours.len() as u32) as usize]);
                }
            }
            let before = city.shapes.clone();
            let batches = batch_shapes(before.clone(), v2(0.0, 0.0), camera.viewport);
            assert!(batches.len() < before.len(), "batching should merge shapes at yaw {yaw}");
            let after: Vec<Shape> = batches.into_iter().flatten().collect();
            for y in (3..600).step_by(13) {
                for x in (3..800).step_by(13) {
                    let at = v2(x as f32 + 0.31, y as f32 + 0.17);
                    let key = |colour: Option<Hsla>| {
                        colour.map(|c| (c.h.to_bits(), c.s.to_bits(), c.l.to_bits(), c.a.to_bits()))
                    };
                    assert_eq!(key(top(&after, at)), key(top(&before, at)), "at {at:?}, yaw {yaw}, pitch {pitch}");
                }
            }
        }
    }

    #[test]
    fn no_plate_covers_a_nearer_one() {
        let seed = banyan_client::demo::seed(0.0);
        // Repeat the demo files, in their own folders, until there are over 800:
        // only then does the layout use the flat rectangles this check is about.
        let reps = (801 + seed.files.len() - 1) / seed.files.len().max(1);
        let files = (0..reps)
            .flat_map(|rep| {
                seed.files.iter().map(move |file| banyan_client::model::GraphFile {
                    id: format!("{}#{rep}", file.id),
                    path: format!("{}#{rep}", file.path),
                    language: file.language.clone(),
                    size: file.size,
                })
            })
            .collect();
        let inputs = inputs_from("", files, Vec::new(), Vec::new());
        let graph = Graph::layout_framed(inputs.files, inputs.edges, 2, city_aspect());
        assert!(graph.clusters.iter().all(|cluster| cluster.flat), "this check needs rectangle plates");
        for turn in 0..12 {
            let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 60.0);
            camera.yaw.snap(turn as f32 * 0.55);
            camera.pitch.snap(0.35);
            let mut city = City::new(&camera);
            let mut painted: Vec<&str> = Vec::new();
            for cluster in plates(&graph, &camera) {
                let from = city.shapes.len();
                if cluster.flat {
                    let low = v2(cluster.center.x - cluster.half.x, cluster.center.y - cluster.half.y);
                    let high = v2(cluster.center.x + cluster.half.x, cluster.center.y + cluster.half.y);
                    city.rect_plate(low, high, PLATE_THICK, gpui_kit::white());
                } else {
                    city.plate(
                        v2(cluster.center.x, cluster.center.y),
                        cluster.radius,
                        (cluster.radius * 0.08).min(9.0 / 60.0),
                        gpui_kit::white(),
                    );
                }
                painted.resize(painted.len() + city.shapes.len() - from, cluster.path.as_str());
            }
            // Sample along every plate at 0.95 of its half sizes. The plate on
            // top at each point must be the plate the point was sampled on, so a
            // farther plate never paints over a nearer one's own plate.
            for cluster in &graph.clusters {
                let centre = v2(cluster.center.x, cluster.center.y);
                let mut samples = Vec::new();
                for i in 0..16 {
                    let f = -0.95 + 1.9 * i as f32 / 15.0;
                    samples.push(v2(centre.x + f * cluster.half.x, centre.y - 0.95 * cluster.half.y));
                    samples.push(v2(centre.x + f * cluster.half.x, centre.y + 0.95 * cluster.half.y));
                    samples.push(v2(centre.x - 0.95 * cluster.half.x, centre.y + f * cluster.half.y));
                    samples.push(v2(centre.x + 0.95 * cluster.half.x, centre.y + f * cluster.half.y));
                }
                for ground in samples {
                    let at = city.at(ground, 0.0);
                    let top = city.shapes.iter().zip(&painted).rev().find_map(|(shape, path)| match shape {
                        Shape::Face(corners, _) => city::inside(corners, at).then_some(*path),
                        Shape::Line(..) => None,
                    });
                    assert_eq!(top, Some(cluster.path.as_str()), "turned {turn} at {ground:?}");
                }
            }
        }
    }

    fn read_at(path: &str, created: Millis) -> ToolPart {
        ToolPart {
            id: format!("tool-{path}-{created}"),
            name: "read".into(),
            state: ToolState::Running { input: serde_json::json!({ "path": path }), metadata: serde_json::Value::Null },
            time: PartTime { created, ran: None, completed: None },
        }
    }

    #[test]
    fn touches_stop_at_the_moment() {
        let graph = small_graph();
        let session = graph.index_of("src/auth/session.ts").unwrap_or(99);
        let tools = [1_000.0, 9_000.0].map(|created| read_at("src/auth/session.ts", created));
        let inputs = tools.each_ref().map(|tool| ToolInput { session: "s1", folder: "", agent: "Mira", tool });
        let before = collect(&inputs, 5_000.0, &graph, "/work/harbor");
        assert_eq!(before.touches.len(), 1);
        assert_eq!(before.touches[0].node, session);
        assert_eq!(before.touches[0].at, 1_000.0);
        let after = collect(&inputs, 9_500.0, &graph, "/work/harbor");
        assert_eq!(after.touches.len(), 2);
        // Only the touch inside the last eight seconds stays lit.
        let lit: Vec<_> = after.touches.iter().filter(|touch| 9_500.0 - touch.at < TOUCH_MS).collect();
        assert_eq!(lit.len(), 1);
        assert_eq!(lit[0].at, 9_000.0);
        assert_eq!(after.last_by_agent.get("s1").map(|entry| entry.0), Some(session));
    }

    #[test]
    fn a_patch_marks_every_file_it_changed() {
        let graph = small_graph();
        let files = ["src/auth/tokens.ts", "/work/harbor/src/payments/invoices.ts"];
        let mut tool = read_at("", 1_000.0);
        tool.name = "patch".into();
        tool.state = ToolState::Completed {
            input: serde_json::json!({ "patchText": "*** Begin Patch" }),
            content: Vec::new(),
            metadata: serde_json::json!({ "files": files.map(|file| serde_json::json!({ "file": file, "patch": "" })) }),
        };
        let input = ToolInput { session: "s1", folder: "/work/harbor", agent: "Mira", tool: &tool };
        let seen = collect(&[input], 5_000.0, &graph, "/work/harbor");
        let ix = |path: &str| graph.index_of(path).expect("a file of the map");
        assert_eq!(seen.edited, HashSet::from([ix("src/auth/tokens.ts"), ix("src/payments/invoices.ts")]));
    }

    #[test]
    fn paths_reach_their_own_file_and_no_other() {
        let file = |path: &str| GraphFile { id: path.into(), path: path.into(), ..Default::default() };
        let folder = "C:\\work\\harbor";
        let files = ["index.ts", "src\\auth\\session.ts"].map(|path| file(&format!("{folder}\\{path}")));
        let inputs = inputs_from(folder, files.to_vec(), Vec::new(), Vec::new());
        let graph = Graph::layout(inputs.files, inputs.edges, 2);
        let name = |path: &str, from: &str| {
            file_at(&graph, path, from, &inputs.root).map(|ix| graph.nodes[ix as usize].path.clone())
        };
        let session = Some("src/auth/session.ts".to_owned());
        assert_eq!(name("./src/auth/session.ts", folder), session);
        assert_eq!(name("c:/work/harbor/src/auth/session.ts", folder), session);
        assert_eq!(name("C:\\work\\harbor\\src\\auth\\session.ts", folder), session);
        assert_eq!(name("../auth/session.ts", "C:\\work\\harbor\\src\\db"), session);
        assert_eq!(name("D:\\trees\\one\\src\\auth\\session.ts", "D:\\trees\\one"), session);
        assert_eq!(name("C:\\work\\harbor\\src\\new\\index.ts", folder), None);
        assert_eq!(name("C:\\other\\index.ts", folder), None);
        assert_eq!(name("lib/src/auth/session.ts", folder), None);
    }

    #[test]
    fn a_failed_edit_changes_nothing_and_the_last_touch_shows() {
        let graph = small_graph();
        let mut edit = read_at("src/auth/tokens.ts", 4_000.0);
        edit.name = "edit".into();
        let mut failed = read_at("src/payments/invoices.ts", 4_000.0);
        failed.name = "edit".into();
        failed.state = ToolState::Error {
            input: serde_json::json!({ "path": "src/payments/invoices.ts" }),
            error: Default::default(),
            content: Vec::new(),
            metadata: serde_json::Value::Null,
        };
        let read = read_at("src/auth/tokens.ts", 1_000.0);
        let inputs = [("lead", &edit), ("lead", &failed), ("scout", &read)];
        let inputs = inputs.map(|(session, tool)| ToolInput { session, folder: "", agent: "Mira", tool });
        let seen = collect(&inputs, 5_000.0, &graph, "/work/harbor");
        let tokens = graph.index_of("src/auth/tokens.ts").expect("a file of the map");
        assert_eq!(seen.edited, HashSet::from([tokens]));
        let last = seen.touches.iter().rfind(|touch| touch.node == tokens).expect("a touch");
        assert_eq!((last.kind, last.at), (ToolKind::Edit, 4_000.0));
    }

    #[test]
    fn a_build_is_over_only_when_it_stops_running() {
        let outcome = |build: serde_json::Value| build_outcome(&serde_json::json!({ "build": build }));
        assert_eq!(outcome(serde_json::json!({ "status": "running", "phase": "indexing" })), None);
        assert_eq!(outcome(serde_json::json!({ "status": "completed" })), Some(Ok(())));
        let failed = serde_json::json!({ "status": "failed", "error": "No space left" });
        assert_eq!(outcome(failed), Some(Err("No space left".to_owned())));
    }

    #[test]
    fn group_colours_stay_put_between_reloads() {
        let first = small_graph();
        let second = small_graph();
        let palette = crate::theme::Scheme::find("neutral").palette(true);
        for node in &first.nodes {
            let again = second.nodes.get(second.index_of(&node.path).unwrap_or(99) as usize).expect("same files");
            assert_eq!(again.cluster, node.cluster);
            let color = |graph: &Graph, cluster: u32| group_color(&palette, &graph.clusters[cluster as usize].path);
            assert_eq!(color(&first, node.cluster), color(&second, again.cluster));
        }
    }

    #[test]
    fn blast_radius_counts_by_distance() {
        let graph = small_graph();
        let tokens = graph.index_of("src/auth/tokens.ts").unwrap_or(99);
        let (counts, dist) = blast_counts(&graph, &[tokens], 3);
        // session imports tokens; passkey-routes and invoices import session.
        assert_eq!(counts, [1, 1, 2, 0]);
        assert_eq!(dist.len(), 3);
    }

    #[test]
    fn arcs_cross_one_step_outward_only() {
        // Direct dependents arc in both modes.
        assert_eq!(arc_step(1, 0, false), Some(1));
        assert_eq!(arc_step(1, 0, true), Some(1));
        // Further steps arc only for "What can break".
        assert_eq!(arc_step(2, 1, false), None);
        assert_eq!(arc_step(2, 1, true), Some(2));
        assert_eq!(arc_step(3, 2, true), Some(3));
        // Same step, inward and skipped steps never arc.
        assert_eq!(arc_step(1, 1, true), None);
        assert_eq!(arc_step(0, 1, true), None);
        assert_eq!(arc_step(3, 1, true), None);
        assert_eq!(arc_step(0, 0, true), None);
    }

    #[test]
    fn floors_spread_between_unused_and_most_used() {
        // Floors follow rank in the whole city, not the raw count.
        let file =
            |path: &str| FileInput { path: path.to_owned(), language: "TypeScript".into(), symbols: 3, size: 10.0 };
        let mut files = vec![file("f0.ts"), file("f1.ts")];
        let mut edges = Vec::new();
        for i in 2..100u32 {
            files.push(file(&format!("f{i}.ts")));
        }
        for i in 2..61u32 {
            edges.push(EdgeInput { from: i, to: 0, weight: 1.0 });
        }
        for i in 61..81u32 {
            edges.push(EdgeInput { from: i, to: 1, weight: 1.0 });
        }
        let graph = Graph::layout(files, edges, 2);
        let floors = rank_floors(&graph);
        assert_eq!(floors[0], 7);
        assert_eq!(floors[1], 5);
        assert_eq!(floors.iter().filter(|f| **f == 7).count(), 1);
        assert!(floors.iter().filter(|f| **f == 5).count() <= 4);
        assert_eq!(*floors.iter().max().unwrap(), 7);
        assert_eq!(*floors.iter().min().unwrap(), 1);
    }

    #[test]
    fn district_name_anchors_land_inside_their_own_plate() {
        let file = |path: String| FileInput { path, language: "TypeScript".into(), symbols: 3, size: 10.0 };
        let mut files = Vec::new();
        for top in 0..6 {
            for mid in 0..4 {
                for i in 0..40 {
                    files.push(file(format!("top{top}/mid{mid}/f{i}.ts")));
                }
            }
        }
        let graph = Graph::layout_framed(files, Vec::new(), 2, city_aspect());
        let mut camera = Camera::new(v3(0.0, 0.0, 0.0), 30.0);
        camera.viewport = v2(1200.0, 900.0);
        camera.pitch.snap(PITCH);
        camera.yaw.snap(YAW);
        let city = City::new(&camera);
        let mut shown = 0;
        for cluster in &graph.clusters {
            if let Some(at) = district_anchor(&camera, &city, cluster, width(&cluster.label)) {
                shown += 1;
                let ground = camera.ground(at);
                assert!(
                    ground.x >= cluster.center.x - cluster.half.x
                        && ground.x <= cluster.center.x + cluster.half.x
                        && ground.z >= cluster.center.y - cluster.half.y
                        && ground.z <= cluster.center.y + cluster.half.y,
                    "anchor for {} lands outside its plate",
                    cluster.path
                );
            }
        }
        assert!(shown > 0, "some districts should have room for their name");
    }

    #[test]
    fn path_display_joins_file_names() {
        let graph = small_graph();
        let routes = graph.index_of("src/auth/passkey-routes.ts").unwrap_or(99);
        let tokens = graph.index_of("src/auth/tokens.ts").unwrap_or(99);
        let path = graph.path_between(routes, tokens).expect("a path");
        assert_eq!(path_text(&graph, &path), "passkey-routes.ts -> session.ts -> tokens.ts");
    }
}
