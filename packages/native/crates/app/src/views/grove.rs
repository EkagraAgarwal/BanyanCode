//! The living banyan: the open session as a tree that grows while its agents work.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use banyan_client::{Change, Id, MessageBody, Millis, Outcome, Part, RunState, ToolKind, ToolPart, ToolState};
use banyan_scene::anim::{Follow, frame_dt};
use banyan_scene::camera::Camera;
use banyan_scene::math::{V2, v2, v3};
use banyan_scene::tree::{self, Growth, LeafInput, LimbInput, Role, Shape, Tag, Tree, Voxels};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent,
    SharedString, Subscription, Task, Window, canvas, div, px,
};

use crate::pace::{self, Pace};
use crate::paint::{Album, Painting, Shapes, Whole, mix, turn_to};
use crate::settings::{Settings, TreeNames, TreeShape};
use crate::state::{AppState, Signal, Stage, now};
use crate::theme::{Palette, SceneColours, scene_row};
use crate::views::fleet::card::{self, Bucket};
use crate::views::fleet::rows::{self, Row};
use crate::views::follow::FollowView;
use crate::words;

const TAG_WIDTH: f32 = 150.0;
const TAG_HEIGHT: f32 = 44.0;
/// Below this a pane has no room for names beside the islands.
const NARROW: f32 = 380.0;
/// Quiet motion (sway, slow rotation, falling leaves) runs at this step: fast
/// enough that the motion reads smooth, slow enough that a settled camera does
/// not repaint the whole tree at display rate. Camera moves run at display rate
/// instead; see `step`.
const QUIET_STEP: Duration = Duration::from_millis(66);
/// How often a tree that turns or grows by itself is drawn. It turns so slowly that nothing moves more
/// than a pixel between two of these.
const TURN_STEP: Duration = Duration::from_millis(33);
/// Shades between full colour and stepped back. Each is a new picture, so there are few.
const SPOT_STEPS: f32 = 6.0;

pub struct Grove {
    state: Entity<AppState>,
    tree: Tree,
    camera: Camera,
    /// Local time of second zero on the tree's clock. Small numbers keep animation smooth.
    zero: Millis,
    limbs: Vec<LimbNote>,
    /// Eases to a stop when nobody works, so a finished session costs no frames.
    wind: Follow,
    last: Instant,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The user moved the camera, so it no longer follows the tree.
    free: bool,
    drag: Option<Drag>,
    hover: Option<Hover>,
    voxels: Voxels,
    tags: Vec<Tag>,
    /// Smoothed label opacities with their last occlusion class (0 shown, 1 dimmed, 2 hidden).
    tag_state: HashMap<usize, (f32, u8)>,
    /// The camera has not been placed yet, so it must not fly in from nowhere.
    fresh: bool,
    frame_task: Option<Task<()>>,
    /// A display frame is already asked for, so step must not ask twice.
    next_frame: bool,
    /// Step wants quiet frames: the sleeping timer keeps waking while this holds, once every `beat`.
    quiet: bool,
    beat: Duration,
    turned: Instant,
    /// The inputs the tree was last synced from, so a sync that changes nothing
    /// does not redraw either.
    limb_inputs: Vec<LimbInput>,
    /// When everything was done, on the tree's clock.
    bloom: Option<f32>,
    leaf_inputs: Vec<LeafInput>,
    synced_moment: Option<Millis>,
    /// What the cubes were last worked out for, and when. The window repaints for
    /// every streamed word; the same cubes serve until something here changes.
    drawn_for: Option<Drawn>,
    drawn_at: Instant,
    /// Cubes were still growing in the last picture.
    growing: bool,
    /// Lamps, water or a fresh call were still changing in the last picture.
    alive: bool,
    raw_tags: Vec<Tag>,
    /// How many steps of each kind the tree shows.
    counts: [usize; KINDS.len()],
    /// Only the cubes of this kind of step keep their colour.
    only: Option<Role>,
    /// The agent pointed at in another view, and how far the other trees have stepped back for it.
    spot: (Option<usize>, Follow),
    /// Agents that finished in earlier turns and left the tree.
    earlier: usize,
    /// The chosen agent, as the panel beside the tree shows it. Read again once a second at most.
    chosen: Option<(Instant, Row)>,
    /// What that agent has in hand, live.
    hand: Entity<FollowView>,
    /// The painted shapes of the last picture, kept while the same picture shows.
    picture: Option<Picture>,
    album: Album,
    pace: Pace,
    /// Local clock read at most once a minute, when a frame is drawn anyway.
    clock_hour: u32,
    clock_month: u32,
    clock_at: Instant,
    _subscriptions: Vec<Subscription>,
}

/// The camera (focus, yaw, pitch, zoom, viewport), shape, motion, animals and water speed.
type Drawn = ([f32; 8], Shape, bool, bool, f32);

/// The kinds of step the row under the tree names, in its order.
const KINDS: [(Role, &str); 7] = [
    (Role::Read, "Read"),
    (Role::Search, "Search"),
    (Role::Edit, "Edit"),
    (Role::Shell, "Run"),
    (Role::Verify, "Check"),
    (Role::Web, "Web"),
    (Role::Agent, "Agent"),
];

/// How much nearer the camera comes to a chosen island, and how far it turns from the middle to it.
const NEARER: f32 = 1.7;
const LEAN: f32 = 0.75;

struct Picture {
    only: Option<Role>,
    spot: (Option<usize>, u8),
    bounds: Bounds<Pixels>,
    colours: SceneColours,
    painting: Painting,
}

/// What a limb's label says.
#[derive(PartialEq)]
struct LimbNote {
    id: Id,
    name: SharedString,
    status: SharedString,
    state: Growth,
}

impl LimbNote {
    /// About how wide the label is, so that labels keep apart without holding more room than they need.
    fn width(&self) -> f32 {
        let name = self.name.chars().count().min(24) as f32 * 7.6;
        let status = self.status.chars().count() as f32 * 6.4 + 12.0;
        name.max(status).min(TAG_WIDTH)
    }
}

/// Whether a step is over. A timer that wakes a little early counts.
fn passed(since: Duration, step: Duration) -> bool {
    since + step / 8 >= step
}

/// Marks the boxes that would lie over one that comes earlier in order. A touch is allowed.
fn keep_apart<K: Ord>(boxes: &[(K, [f32; 4])]) -> Vec<bool> {
    const TOUCH: f32 = 3.0;
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|a, b| boxes[*a].0.cmp(&boxes[*b].0));
    let mut covered = vec![false; boxes.len()];
    let mut placed: Vec<[f32; 4]> = Vec::with_capacity(boxes.len());
    for ix in order {
        let [left, top, right, bottom] = boxes[ix].1;
        covered[ix] = placed.iter().any(|other| {
            right.min(other[2]) - left.max(other[0]) > TOUCH && bottom.min(other[3]) - top.max(other[1]) > TOUCH
        });
        if !covered[ix] {
            placed.push(boxes[ix].1);
        }
    }
    covered
}

/// The islands stand closer together in a narrow pane, so names are cut shorter instead of covering a neighbour.
fn tag_width(pane: f32) -> f32 {
    if (NARROW..640.0).contains(&pane) { 108.0 } else { TAG_WIDTH }
}

struct Drag {
    from: Point<Pixels>,
    last: Point<Pixels>,
    moved: bool,
}

#[derive(PartialEq)]
struct Hover {
    at: V2,
    text: SharedString,
    limb: Option<usize>,
}

impl Grove {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => this.replant(cx),
                Signal::Playhead | Signal::Focus => this.sync(cx),
                Signal::Pointed => cx.notify(),
                Signal::Store(Change::Inbox(_) | Change::Catalog) => {}
                Signal::Store(_) => pace::follow(this, |this| &mut this.pace, Self::sync, cx),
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
        let (clock_hour, clock_month) = local_clock();
        let hand = cx.new(|cx| FollowView::new(state.clone(), Some(Stage::Grove), cx));
        let mut grove = Self {
            state,
            tree: Tree::new(0.0),
            camera: Camera::new(v3(0.0, 2.4, 0.0), 90.0),
            zero: now(),
            limbs: Vec::new(),
            wind: Follow::at(0.0),
            last: Instant::now(),
            bounds: Rc::default(),
            free: false,
            drag: None,
            hover: None,
            voxels: Voxels::default(),
            tags: Vec::new(),
            tag_state: HashMap::new(),
            fresh: true,
            frame_task: None,
            next_frame: false,
            quiet: false,
            beat: QUIET_STEP,
            turned: Instant::now(),
            limb_inputs: Vec::new(),
            bloom: None,
            leaf_inputs: Vec::new(),
            synced_moment: None,
            drawn_for: None,
            drawn_at: Instant::now(),
            growing: false,
            alive: false,
            raw_tags: Vec::new(),
            counts: Default::default(),
            only: None,
            spot: (None, Follow::at(0.0)),
            earlier: 0,
            chosen: None,
            hand,
            picture: None,
            album: Album::default(),
            pace: Pace::default(),
            clock_hour,
            clock_month,
            clock_at: Instant::now(),
            _subscriptions: subscriptions,
        };
        grove.camera.yaw.snap(tree::RESTING.0);
        grove.camera.pitch.snap(tree::RESTING.1);
        grove.replant(cx);
        grove
    }

    /// Another session: a new tree grows out of the ground.
    fn replant(&mut self, cx: &mut Context<Self>) {
        self.zero = now();
        self.tag_state.clear();
        self.tree = Tree::new(0.0);
        self.free = false;
        self.hover = None;
        self.sync(cx);
        // The clock restarted, so even the same session is a new picture.
        cx.notify();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        // A finished agent stays until the next turn begins. Its row moves down the Agents page then.
        let earlier = state.earlier();
        let family: Vec<Id> = state.family().into_iter().filter(|id| !earlier.contains(id)).collect();
        let mut counts = [0; KINDS.len()];
        let mut bloom: Option<Millis> = None;
        let mut busy = false;
        let moment = state.playhead;
        let seconds = |at: Millis| ((at - self.zero) / 1000.0).max(-90_000.0) as f32;
        let mut limbs = Vec::with_capacity(family.len().max(1));
        let mut leaves = Vec::new();
        let mut notes = Vec::with_capacity(family.len());
        for (ix, id) in family.iter().enumerate() {
            let Some(session) = state.store.session(id) else { continue };
            let messages = state.store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
            let asks = moment.is_none()
                && (state.store.permissions.iter().any(|ask| ask.session == *id)
                    || state.store.forms.iter().any(|form| form.session == *id));
            let work = Work::of(session.run, session.info.outcome, messages, moment, ix == 0, asks);
            let tools = || {
                messages.iter().flat_map(|message| match &message.body {
                    MessageBody::Assistant(assistant) => assistant.content.as_slice(),
                    _ => &[],
                })
            };
            let mut last: Option<&ToolPart> = None;
            let mut calls = 0;
            for part in tools() {
                let Part::Tool(tool) = part else { continue };
                leaves.push(LeafInput {
                    key: tool.id.clone(),
                    limb: limbs.len(),
                    role: role_of(ToolKind::of(&tool.name)),
                    born: seconds(tool.time.created),
                    failed: matches!(tool.state, ToolState::Error { .. }),
                    live: moment.is_none() && tool.state.is_live() && session.run.is_live(),
                });
                if moment.is_none_or(|moment| tool.time.created <= moment) {
                    last = Some(tool);
                    calls += 1;
                    let role = role_of(ToolKind::of(&tool.name));
                    if let Some(ix) = KINDS.iter().position(|(kind, _)| *kind == role) {
                        counts[ix] += 1;
                    }
                }
            }
            busy |= matches!(work.growth, Growth::Growing | Growth::Waiting);
            // The tree blossoms once the lead has done what it was asked.
            if ix == 0 && calls > 0 && session.info.outcome == Some(Outcome::Succeeded) {
                bloom = messages.iter().rev().find_map(|message| message.time.completed);
            }
            let created = session.info.time.created;
            limbs.push(LimbInput {
                id: id.to_string(),
                parent: session
                    .info
                    .parent
                    .as_ref()
                    .map(|parent| family.iter().position(|one| one == parent).unwrap_or_default()),
                born: seconds(created),
                ended: work.ended.map(seconds),
                state: work.growth,
            });
            let name = session.info.title.clone().or_else(|| session.info.agent.clone());
            let status = match (work.growth, last) {
                (_, _) if ix == 0 => "Lead agent".into(),
                (Growth::Waiting, _) => "Needs you".into(),
                (Growth::Done, _) if calls == 0 => "Done".into(),
                (Growth::Done, _) if calls == 1 => "Done, 1 step".into(),
                (Growth::Done, _) => format!("Done, {calls} steps"),
                (Growth::Failed, _) => "Failed".into(),
                (_, Some(tool)) => words::action(tool),
                (_, None) => "Starting".into(),
            };
            notes.push(LimbNote {
                id: id.clone(),
                name: name.unwrap_or_else(|| "Agent".into()).into(),
                status: status.into(),
                state: work.growth,
            });
        }
        if limbs.is_empty() {
            limbs.push(LimbInput { id: "seed".into(), parent: None, born: -10.0, ended: None, state: Growth::Resting });
        }
        let bloom = bloom.filter(|_| !busy).map(seconds);
        let changed = self.limb_inputs != limbs
            || self.bloom != bloom
            || self.leaf_inputs != leaves
            || self.limbs != notes
            || self.synced_moment != moment;
        self.tree.sync(&limbs, &leaves);
        self.tree.bloom(bloom);
        self.bloom = bloom;
        self.limb_inputs = limbs;
        self.leaf_inputs = leaves;
        self.limbs = notes;
        self.synced_moment = moment;
        self.earlier = earlier.len();
        self.counts = counts;
        self.chosen = None;
        if self.only.is_some_and(|only| !KINDS.iter().zip(counts).any(|((kind, _), count)| *kind == only && count > 0))
        {
            self.only = None;
        }
        if changed {
            self.drawn_for = None;
        }
        // A paced frame is already coming and will draw this tree. Notifying
        // here as well would let every streaming beat redraw, timer or not.
        if changed && self.frame_task.is_none() && !self.next_frame {
            cx.notify();
        }
    }

    /// Wakes every `beat` while step wants quiet frames. Deadlines are
    /// anchored, so a late wake shortens the next sleep instead of drifting:
    /// sleeping a flat step per frame would compound timer and present delays
    /// and run the quiet motion at half its intended rate.
    fn schedule_quiet(&mut self, cx: &mut Context<Self>) {
        if self.frame_task.is_some() {
            return;
        }
        self.frame_task = Some(cx.spawn(async move |this, cx| {
            let mut beat = TURN_STEP;
            let mut next = Instant::now() + beat;
            loop {
                cx.background_executor().timer(next.saturating_duration_since(Instant::now())).await;
                next += beat;
                if next <= Instant::now() {
                    next = Instant::now() + beat;
                }
                let keep = this.update(cx, |this, cx| {
                    beat = this.beat;
                    cx.notify();
                    // Drawing asks again; a tree on a hidden tab is not drawn, so its timer ends.
                    let keep = std::mem::take(&mut this.quiet);
                    if !keep {
                        this.frame_task = None;
                    }
                    keep
                });
                if !keep.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    /// Asks for the next display frame, for camera moves and growth.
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

    /// The part of the tree that keeps still, to lay under this view.
    pub fn under(&self) -> Option<Entity<Whole>> {
        self.album.under()
    }

    /// Advances the camera and the wind, and works out this frame's picture.
    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let effects = Settings::get(cx).effects;
        let state = self.state.read(cx);
        let time = ((state.moment() - self.zero) / 1000.0) as f32;
        let dt = frame_dt(self.last.elapsed().as_secs_f32());
        self.last = Instant::now();
        if self.clock_at.elapsed() >= Duration::from_secs(60) {
            let (hour, month) = local_clock();
            self.clock_hour = hour;
            self.clock_month = month;
            self.clock_at = Instant::now();
        }

        let working = self.limbs.iter().any(|limb| limb.state == Growth::Growing);
        self.wind.target = if effects.motion && state.is_live() && working { 1.0 } else { 0.0 };
        let calming = self.wind.step(dt, 1.5);

        let size = self.bounds.get().size;
        self.camera.viewport = v2(f32::from(size.width).max(1.0), f32::from(size.height).max(1.0));
        if !effects.three_d {
            turn_to(&mut self.camera, tree::RESTING.0, tree::RESTING.1);
        }
        let shape = match effects.tree_shape {
            TreeShape::Banyan => Shape::Banyan,
            TreeShape::Layered => Shape::Layered,
        };
        self.voxels.sync_with(&self.tree, shape, effects.animals);
        if !self.free {
            // Fits however the tree is turned. Labels may cover the tips of the limbs; a larger tree is worth more.
            let (reach, low, high) = self.voxels.extent();
            let side = if self.camera.viewport.x > 760.0 { 40.0 } else { 16.0 };
            let room = v2((self.camera.viewport.x - side * 2.0).max(60.0), (self.camera.viewport.y - 120.0).max(60.0));
            // The near edge of the island hangs lower than its middle.
            let height = high - low + 0.9;
            let whole = (room.x / (reach * 1.8)).min(room.y / (height * 0.9)).min(170.0);
            let middle = v3(0.0, (low + high) * 0.5, 0.0);
            // A chosen agent's island comes near, and the rest stays in sight around it.
            let chosen = state.focus.as_ref().filter(|id| self.limbs.first().is_some_and(|lead| lead.id != **id));
            let island = chosen.and_then(|id| self.tree.center_of(id));
            self.camera.zoom.target = if island.is_some() { (whole * NEARER).min(170.0) } else { whole };
            self.camera.look_at(island.map_or(middle, |island| v3(island.x * LEAN, middle.y, island.z * LEAN)));
        }
        let camera_moving = self.camera.step(if self.fresh || !effects.motion { 10.0 } else { dt });
        let mut moving = camera_moving;
        self.fresh = size.width <= px(1.0);
        let alive = effects.motion && (working || self.wind.value > 0.0);
        if effects.three_d && effects.turning && self.drag.is_none() {
            // Words that stream in redraw the window more often than the tree has to turn.
            let since = self.turned.elapsed();
            if passed(since, TURN_STEP) {
                self.camera.yaw.snap(self.camera.yaw.value + frame_dt(since.as_secs_f32()) * 0.05 * self.wind.value);
                self.turned = Instant::now();
            }
        }
        let flow = if effects.water_follows {
            1.0 + self
                .limbs
                .iter()
                .enumerate()
                .filter(|(ix, limb)| *ix > 0 && limb.state == Growth::Growing && self.voxels.shown(*ix))
                .count() as f32
        } else {
            1.0
        };
        let camera = &self.camera;
        let [x, y, z] = [0, 1, 2].map(|axis: usize| camera.focus[axis].value);
        let view =
            [x, y, z, camera.yaw.value, camera.pitch.value, camera.zoom.value, size.width.into(), size.height.into()];
        let wanted = (view, shape, alive, effects.animals, flow);
        let since = self.drawn_at.elapsed();
        let due_names = self.drawn_for != Some(wanted) || (self.growing && passed(since, TURN_STEP));
        let due = self.alive && passed(since, QUIET_STEP);
        if due || due_names {
            let frame = self.voxels.facets(&self.tree, shape, time, &self.camera, alive, flow);
            (self.growing, self.alive) = (frame.moving && state.is_live(), frame.alive && state.is_live());
            // Lamps and water never move a name, so names wait for the view or the tree to change.
            if due_names {
                self.raw_tags = self.tree.tags(
                    time,
                    self.voxels.drawn(),
                    |ix| self.voxels.shown(ix),
                    |ix| self.limbs.get(ix).map_or(TAG_WIDTH, LimbNote::width).min(tag_width(self.camera.viewport.x)),
                );
            }
            self.drawn_for = Some(wanted);
            self.drawn_at = Instant::now();
            self.picture = None;
        }
        moving |= self.growing || self.alive;
        // Pointing at the tree itself must not dim it under the pointer.
        let pointed = state.pointed.as_ref().filter(|_| self.hover.is_none() && self.drag.is_none());
        let pointed = pointed.and_then(|id| self.limbs.iter().position(|limb| limb.id == *id));
        if pointed.is_some() {
            self.spot.0 = pointed;
        }
        self.spot.1.target = if pointed.is_some() { 1.0 } else { 0.0 };
        let stepping_back = self.spot.1.step(if effects.motion { dt } else { 10.0 }, 16.0);
        moving |= stepping_back;
        let focus = state.focus.as_ref().and_then(|id| self.limbs.iter().position(|limb| &limb.id == id));
        let hover = self.hover.as_ref().and_then(|hover| hover.limb);
        self.tags = self.smooth_tags(self.raw_tags.clone(), dt, effects.motion, effects.tree_names, focus, hover);
        moving |= self.tag_state.values().any(|(alpha, _)| (0.02..0.999).contains(alpha));
        let turning = effects.three_d && effects.turning && self.wind.value > 0.0;
        moving |= calming || turning;
        // Motion nobody can see costs a core for nothing: only animate a visible window.
        if moving && effects.motion && window.is_window_active() {
            if camera_moving || stepping_back {
                self.quiet = false;
                self.schedule_next_frame(window, cx);
            } else {
                self.quiet = true;
                self.beat = if self.growing || turning { TURN_STEP } else { QUIET_STEP };
                self.schedule_quiet(cx);
            }
        } else {
            self.quiet = false;
        }
    }

    /// Fades labels between shown, dimmed and hidden over about 150 ms. The
    /// thresholds differ by direction (dim at .44/.36, hide at .74/.68 hidden),
    /// so a label near a border does not flicker.
    fn smooth_tags(
        &mut self,
        raw: Vec<Tag>,
        dt: f32,
        motion: bool,
        names: TreeNames,
        focus_ix: Option<usize>,
        hover_ix: Option<usize>,
    ) -> Vec<Tag> {
        if names == TreeNames::Never {
            self.tag_state.clear();
            return Vec::new();
        }
        let rate = if motion { (dt / 0.15).clamp(0.0, 1.0) } else { 1.0 };
        let mut out = Vec::with_capacity(raw.len());
        let covered = self.covered(&raw, focus_ix, hover_ix);
        for (mut tag, covered) in raw.into_iter().zip(covered) {
            if names == TreeNames::Click && Some(tag.limb) != focus_ix && Some(tag.limb) != hover_ix {
                continue;
            }
            let (alpha, class) = self.tag_state.get(&tag.limb).copied().unwrap_or((tag.alpha, 0));
            let dim_at = if class >= 1 { 0.36 } else { 0.44 };
            let hide_at = if class == 2 { 0.68 } else { 0.74 };
            let class = if tag.hidden > hide_at {
                2
            } else if tag.hidden > dim_at {
                1
            } else {
                0
            };
            let covered = covered || self.outside(&tag);
            let target = match class {
                _ if covered => 0.0,
                2 => 0.0,
                1 => 0.35 * tag.grown,
                _ => tag.grown,
            };
            let alpha = alpha + (target - alpha) * rate;
            self.tag_state.insert(tag.limb, (alpha, class));
            if alpha <= 0.02 && (class == 2 || covered) {
                continue;
            }
            tag.alpha = alpha;
            out.push(tag);
        }
        out
    }

    /// Which names would lie over a more important one. Many agents at work leave no room for all of
    /// them, and names never move, so those step back until their tree is pointed at.
    fn covered(&self, tags: &[Tag], focus: Option<usize>, hover: Option<usize>) -> Vec<bool> {
        let rank = |tag: &Tag| match self.limbs.get(tag.limb).map(|limb| &limb.state) {
            _ if [focus, hover, self.spot.0.filter(|_| self.spot.1.target > 0.0)].contains(&Some(tag.limb)) => 0,
            _ if tag.limb == 0 => 1,
            Some(Growth::Waiting | Growth::Failed) => 2,
            Some(Growth::Growing) => 3,
            _ => 4,
        };
        let height = self.tag_height();
        let boxes: Vec<_> = tags
            .iter()
            .map(|tag| {
                let corner = self.tag_corner(tag);
                let box_wide = self.tag_box();
                let wide = self.limbs.get(tag.limb).map_or(box_wide, LimbNote::width).min(box_wide);
                let shown = self.tag_state.get(&tag.limb).is_some_and(|(alpha, _)| *alpha > 0.5);
                let left = corner.x + (box_wide - wide) * 0.5;
                // Two of the same rank keep the one that already shows, so a turning tree does not make names blink.
                ((rank(tag), !shown, tag.limb), [left, corner.y, left + wide, corner.y + height])
            })
            .collect();
        keep_apart(&boxes)
    }

    fn tag_box(&self) -> f32 {
        let pane = self.camera.viewport.x;
        tag_width(pane).min((pane - 16.0).max(80.0))
    }

    fn tag_height(&self) -> f32 {
        if self.camera.viewport.x < NARROW { 30.0 } else { TAG_HEIGHT }
    }

    /// Where a name's box starts: under the island, centred on its anchor, inside the pane.
    fn tag_corner(&self, tag: &Tag) -> V2 {
        let (pane, wide, high) = (self.camera.viewport, self.tag_box(), self.tag_height());
        v2(
            (tag.anchor.x - wide * 0.5).clamp(4.0, (pane.x - wide - 4.0).max(4.0)),
            tag.anchor.y.clamp(4.0, (pane.y - high - 4.0).max(4.0)),
        )
    }

    /// The island of this name is out of the picture, as happens close up.
    fn outside(&self, tag: &Tag) -> bool {
        let (pane, at) = (self.camera.viewport, tag.anchor);
        at.x < 0.0 || at.x > pane.x || at.y < 0.0 || at.y > pane.y + self.tag_height()
    }

    fn local(&self, at: Point<Pixels>) -> V2 {
        let origin = self.bounds.get().origin;
        v2(f32::from(at.x - origin.x), f32::from(at.y - origin.y))
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.local(event.position);
        if let Some(drag) = &mut self.drag {
            let by = event.position - drag.last;
            let far = event.position - drag.from;
            drag.moved |= f32::from(far.x).hypot(f32::from(far.y)) > 4.0;
            drag.last = event.position;
            if !drag.moved {
                return;
            }
            let by = v2(f32::from(by.x), f32::from(by.y));
            let effects = Settings::get(cx).effects;
            if effects.three_d && !event.modifiers.shift {
                tree::orbit(&mut self.camera, by);
            } else {
                tree::pan(&mut self.camera, by);
                self.free = true;
            }
            self.hover = None;
            return cx.notify();
        }
        let limb = self.voxels.hit(at).map(|face| if face.limb == u16::MAX { 0 } else { face.limb as usize });
        let hover = self.describe(at, cx).map(|text| Hover { at, text, limb });
        let agent = hover.as_ref().and_then(|_| Some(self.limbs.get(limb?)?.id.clone()));
        self.state.update(cx, |state, cx| state.point_at(agent, cx));
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn describe(&self, at: V2, cx: &Context<Self>) -> Option<SharedString> {
        let state = self.state.read(cx);
        let face = self.voxels.hit(at);
        if let Some(key) = face.and_then(|face| self.tree.leaf_key(face.leaf?)) {
            let tool = state.family().iter().find_map(|id| {
                state.store.transcript(id)?.messages.iter().rev().find_map(|message| match &message.body {
                    MessageBody::Assistant(assistant) => assistant.content.iter().find_map(|part| match part {
                        Part::Tool(tool) if tool.id == key => Some(tool),
                        _ => None,
                    }),
                    _ => None,
                })
            })?;
            return Some(words::action(tool).into());
        }
        let ix = face.map(|face| if face.limb == u16::MAX { 0 } else { face.limb as usize })?;
        let limb = self.limbs.get(ix)?;
        Some(limb.name.clone())
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_none_or(|drag| drag.moved) {
            return;
        }
        let at = self.local(event.position);
        if event.click_count == 2 {
            self.reset(cx);
            return;
        }
        let face = self.voxels.hit(at).copied();
        let limb = face.and_then(|face| {
            let ix = if face.limb == u16::MAX { 0 } else { face.limb as usize };
            self.limbs.get(ix).map(|limb| limb.id.clone())
        });
        // In click-names mode a second click on the shown island opens the agent.
        let effects = Settings::get(cx).effects;
        let already = limb.is_some()
            && limb.as_ref() == self.state.read(cx).focus.as_ref()
            && effects.tree_names == TreeNames::Click;
        self.state.update(cx, |state, cx| {
            if already {
                if let Some(id) = &limb {
                    state.open(id.clone(), cx);
                }
            } else {
                state.focus_on(limb, cx);
            }
        });
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.free = false;
        turn_to(&mut self.camera, tree::RESTING.0, tree::RESTING.1);
        cx.notify();
    }

    fn tags(&self, p: Palette, cx: &mut Context<Self>) -> Vec<impl IntoElement + use<>> {
        let focus = self.state.read(cx).focus.clone();
        let spot = (self.spot.0, self.spot.1.value);
        // A narrow pane has no room beside the islands: only the lead, the chosen and the pointed at are named.
        let narrow = self.camera.viewport.x < NARROW;
        let hover = self.hover.as_ref().and_then(|hover| hover.limb);
        let named = |ix: usize| {
            !narrow
                || ix == 0
                || Some(ix) == hover
                || Some(ix) == spot.0
                || self.limbs.get(ix).map(|limb| &limb.id) == focus.as_ref()
        };
        let (tag_w, tag_h) = (self.tag_box(), self.tag_height());
        self.tags
            .iter()
            .filter(|tag| tag.alpha > 0.02)
            .filter(|tag| named(tag.limb))
            .filter_map(|tag| Some((tag, self.limbs.get(tag.limb)?)))
            .map(|(tag, limb)| {
                let corner = self.tag_corner(tag);
                let selected = focus.as_ref() == Some(&limb.id);
                let dot = match limb.state {
                    Growth::Growing => p.sky,
                    Growth::Waiting => p.amber,
                    Growth::Failed => p.coral,
                    Growth::Done | Growth::Resting => p.leaf,
                };
                let id = limb.id.clone();
                let mut name: String = limb.name.chars().take(24).collect();
                if limb.name.chars().count() > 24 {
                    name.push('…');
                }
                let label = SharedString::from(format!("{}, {}", limb.name, limb.status));
                v_flex()
                    .id(SharedString::from(format!("limb-{}", limb.id)))
                    .role(gpui_kit::Role::Button)
                    .aria_label(label)
                    .aria_selected(selected)
                    .tab_index(0)
                    .occlude()
                    .absolute()
                    .left(px(corner.x))
                    .top(px(corner.y))
                    .w(px(tag_w))
                    .h(px(tag_h))
                    .px_1()
                    .items_center()
                    .opacity(if spot.0 == Some(tag.limb) {
                        tag.alpha.max(spot.1)
                    } else {
                        tag.alpha * (1.0 - spot.1 * 0.6)
                    })
                    .on_hover(super::pointing(&self.state, limb.id.clone()))
                    // Coming from its own tree, the tree lets go after the name took over.
                    .on_mouse_move({
                        let (state, id) = (self.state.clone(), limb.id.clone());
                        move |_, _, cx| state.update(cx, |state, cx| state.point_at(Some(id.clone()), cx))
                    })
                    .cursor_pointer()
                    .focus_visible(|tag| tag.bg(p.lifted))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .px_1()
                            // Not seen on empty ground. Over a tree it keeps the name readable.
                            .bg(p.bg.opacity(0.78))
                            .text_size(px(13.))
                            .font_medium()
                            .text_color(if selected { p.lime } else { p.text })
                            .child(SharedString::from(name)),
                    )
                    .when(!narrow, |tag| {
                        tag.child(
                            h_flex()
                                .max_w_full()
                                .px_1()
                                .gap_1()
                                .items_center()
                                .bg(p.bg.opacity(0.78))
                                .child(div().size(px(7.)).flex_none().rounded_full().bg(dot))
                                .child(div().truncate().text_xs().text_color(dot).child(limb.status.clone())),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.state.update(cx, |state, cx| {
                            let next = (state.focus.as_ref() != Some(&id)).then_some(id);
                            state.focus_on(next, cx);
                        })
                    }))
            })
            .collect()
    }

    /// The kinds of step on the tree with their colours, and how to move the camera.
    fn foot(&self, p: Palette, colours: &SceneColours, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let three_d = Settings::get(cx).effects.three_d;
        let wide = f32::from(self.bounds.get().size.width) > 760.0;
        let help = if three_d {
            "Drag to turn, Shift and drag to move, scroll to zoom"
        } else {
            "Drag to move, scroll to zoom"
        };
        let keys = KINDS.iter().zip(self.counts).filter(|(_, count)| *count > 0).map(|((role, name), count)| {
            let (role, on) = (*role, self.only == Some(*role));
            h_flex()
                .id(SharedString::from(format!("tree-kind-{name}")))
                .role(gpui_kit::Role::Button)
                .aria_label(SharedString::from(format!("{name}, {count}")))
                .aria_selected(on)
                .tab_index(0)
                .gap_1()
                .px_1()
                .rounded(p.corners.small)
                .cursor_pointer()
                .text_color(if on { p.text } else { p.muted })
                .when(on, |key| key.bg(p.lifted))
                .hover(|key| key.text_color(p.text))
                .focus_visible(|key| key.text_color(p.text))
                .tooltip(move |window, cx| {
                    Tooltip::new(if on { "Show every cube again" } else { "Show only these cubes" }).build(window, cx)
                })
                .child(div().size(px(9.)).flex_none().bg(colours.tones[scene_row(role, 0)][0][0]))
                .child(format!("{name} {count}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.only = (!on).then_some(role);
                    cx.notify();
                }))
        });
        h_flex()
            .flex_none()
            .gap_2()
            .min_h(px(36.))
            .px_3()
            .border_t_1()
            .border_color(p.line)
            .text_xs()
            .child(h_flex().flex_1().min_w_0().flex_wrap().gap_1().children(keys))
            .when(self.earlier > 0, |foot| {
                foot.child(
                    Button::new("tree-earlier")
                        .ghost()
                        .xsmall()
                        .label(format!("{} from earlier turns", self.earlier))
                        .tooltip("They finished before your newest message. See them on the Agents page")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |state, cx| state.show(Stage::Fleet, cx));
                        })),
                )
            })
            .when(wide, |foot| foot.child(div().flex_none().text_color(p.faint).child(help)))
            .child(self.controls(cx))
    }

    /// What the chosen agent is doing, beside the tree.
    fn chosen(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        // Below this there is no room for both the facts and what the agent has in hand.
        let hand = self.camera.viewport.y >= 520.0;
        let state = self.state.read(cx);
        let id = state.focus.clone()?;
        let paused = state.playhead.is_some();
        let known = self.chosen.take().filter(|(at, row)| row.card.id == id && at.elapsed() < Duration::from_secs(1));
        let (at, row) = known.or_else(|| Some((Instant::now(), Row::of(state, &id, false)?)))?;
        let card = &row.card;
        let now = match card.bucket {
            Bucket::Working => "Working",
            Bucket::NeedsYou => "Needs you",
            Bucket::Stopped => "Stopped",
            Bucket::Done => "Done",
        };
        let fact = |name: &'static str, value: String| {
            h_flex()
                .justify_between()
                .gap_3()
                .child(div().flex_none().text_color(p.muted).child(name))
                .child(div().min_w_0().truncate().child(value))
        };
        let steps = card.steps.iter().rev().take(if hand { 3 } else { 6 }).rev().map(|step| {
            h_flex()
                .gap_2()
                .child(div().size(px(9.)).flex_none().rounded(px(1.5)).bg(if step.failed {
                    p.coral
                } else {
                    p.tool(step.kind)
                }))
                .child(div().min_w_0().truncate().child(step.words.clone()))
        });
        let chat_hidden = !Settings::get(cx).show_chat;
        let edits = card.steps.iter().any(|step| step.kind == ToolKind::Edit);
        let stop = id.clone();
        let panel = v_flex()
            .id("tree-chosen")
            .flex_none()
            .max_h_full()
            .overflow_y_scroll()
            .p_3()
            .gap_3()
            .text_sm()
            .child(h_flex().justify_between().child(div().text_color(rows::tone(p, card)).child(now)).child(
                Button::new("tree-chosen-close").ghost().xsmall().icon(IconName::Close).tooltip("Close").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.focus_on(None, cx));
                    }),
                ),
            ))
            .child(
                v_flex()
                    .child(div().text_base().font_medium().child(card.title.clone()))
                    .child(div().text_color(p.muted).child(row.role.clone())),
            )
            .child(
                v_flex()
                    .gap_1()
                    .when(card.words != now && !hand, |facts| facts.child(fact("Now", card.words.clone())))
                    .child(fact("Time", card::duration(card.elapsed_ms)))
                    .when(card.cost > 0.0, |facts| facts.child(fact("Cost", card::money(card.cost))))
                    .children(card.context.map(|share| fact("Context", format!("{:.0}%", share * 100.0))))
                    .children(row.folder.clone().map(|folder| fact("Folder", folder))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .when(chat_hidden, |actions| {
                        actions.child(
                            Button::new("tree-chosen-chat")
                                .small()
                                .label(if card.bucket == Bucket::NeedsYou { "Answer" } else { "Open chat" })
                                .on_click(|_, _, cx| Settings::change(cx, |settings| settings.show_chat = true)),
                        )
                    })
                    .when(edits, |actions| {
                        actions.child(Button::new("tree-chosen-changes").small().label("See changes").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |state, cx| state.show(Stage::Review, cx));
                            }),
                        ))
                    })
                    .when(card.working && !paused, |actions| {
                        actions.child(Button::new("tree-chosen-stop").danger().small().label("Stop").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |state, cx| state.interrupt(&stop, cx));
                            }),
                        ))
                    }),
            )
            .child(div().pt_1().text_xs().text_color(p.muted).child(match card.step_count {
                0 => "No steps yet".to_owned(),
                1 => "1 step".to_owned(),
                count => format!("{count} steps, newest last"),
            }))
            .child(v_flex().gap_1().text_xs().children(steps));
        self.chosen = Some((at, row));
        Some(
            v_flex()
                .w(px(if hand { 300. } else { 230. }))
                .flex_none()
                .h_full()
                .border_l_1()
                .border_color(p.line)
                .child(panel)
                .when(hand, |side| {
                    side.child(
                        div().flex_1().min_h_0().w_full().border_t_1().border_color(p.line).child(self.hand.clone()),
                    )
                }),
        )
    }

    fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let effects = Settings::get(cx).effects;
        let toggle = |id: &'static str, icon: &'static str, on: bool, tip: &'static str| {
            Button::new(id).ghost().small().icon(Icon::empty().path(icon)).selected(on).tooltip(tip)
        };
        h_flex()
            .flex_none()
            .gap_1()
            .child(
                toggle(
                    "tree-3d",
                    "icons/rotate-3d.svg",
                    effects.three_d,
                    "3D camera: drag to turn the tree, shift and drag to move it",
                )
                .on_click(|_, _, cx| {
                    Settings::change(cx, |s| {
                        s.effects.three_d = !s.effects.three_d;
                    })
                }),
            )
            .child(
                toggle("tree-reset", "icons/maximize.svg", false, "Fit the whole tree")
                    .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
            )
    }
}

/// How far an agent was at a moment.
pub(super) struct Work {
    pub(super) growth: Growth,
    ended: Option<Millis>,
}

impl Work {
    pub(super) fn of(
        run: RunState,
        outcome: Option<Outcome>,
        messages: &[banyan_client::Message],
        moment: Option<Millis>,
        lead: bool,
        asks: bool,
    ) -> Self {
        let last = |before: Millis| messages.iter().rev().find(|message| message.time.created <= before);
        let finished = messages.iter().rev().find_map(|message| message.time.completed);
        if let Some(moment) = moment {
            let busy = last(moment).is_some_and(|message| {
                matches!(message.body, MessageBody::Assistant(_) | MessageBody::User { .. })
                    && message.time.completed.is_none_or(|done| done > moment)
            });
            let over = finished.is_none_or(|done| done <= moment);
            let growth = match (busy, over, lead) {
                (true, ..) | (false, false, _) => Growth::Growing,
                (false, true, true) => Growth::Resting,
                (false, true, false) if outcome == Some(Outcome::Failed) => Growth::Failed,
                (false, true, false) => Growth::Done,
            };
            return Self { growth, ended: finished.filter(|_| growth == Growth::Done) };
        }
        if asks {
            return Self { growth: Growth::Waiting, ended: None };
        }
        if run.is_live() {
            return Self { growth: Growth::Growing, ended: None };
        }
        if run == RunState::Failed || outcome == Some(Outcome::Failed) {
            return Self { growth: Growth::Failed, ended: finished };
        }
        Self { growth: if lead { Growth::Resting } else { Growth::Done }, ended: finished }
    }
}

pub(crate) fn role_of(kind: ToolKind) -> Role {
    match kind {
        ToolKind::Read | ToolKind::Other => Role::Read,
        ToolKind::Search => Role::Search,
        ToolKind::Edit => Role::Edit,
        ToolKind::Shell => Role::Shell,
        ToolKind::Verify => Role::Verify,
        ToolKind::Web => Role::Web,
        ToolKind::Agent => Role::Agent,
    }
}

/// Local hour (0..23) and month (1..12) of the computer's clock.
fn local_clock() -> (u32, u32) {
    let at = now();
    let local = at + words::local_offset(at);
    let secs = (local / 1000.0).floor() as i64;
    let day = secs.div_euclid(86_400);
    #[cfg(feature = "driver")]
    let hour = std::env::var("BANYANCODE_DEMO_HOUR")
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .map_or(secs.rem_euclid(86_400) as u32 / 3600, |hour| hour % 24);
    #[cfg(not(feature = "driver"))]
    let hour = secs.rem_euclid(86_400) as u32 / 3600;
    (hour, month_of_day(day))
}

/// Month 1..12 for days since 1970-01-01.
fn month_of_day(days: i64) -> u32 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    (if mp < 10 { mp + 3 } else { mp - 9 }) as u32
}

impl Render for Grove {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step(window, cx);
        let p = Palette::of(cx);
        let (known, this) = (self.bounds.clone(), cx.entity());
        let effects = Settings::get(cx).effects;
        let mut colours = SceneColours::for_choice(effects.tree_colours, &p);
        colours = colours.in_season(effects.tree_season, self.clock_month);
        if effects.day_night {
            colours = colours.at_hour(self.clock_hour);
        }
        let only = self.only;
        let spot = (self.spot.0, (self.spot.1.value * SPOT_STEPS).round() as u8);
        let foot = self.foot(p, &colours, cx);
        let hidden = self.voxels.hidden_count();
        let waiting = {
            let state = self.state.read(cx);
            // The demo's waiting agent only waits while the demo is told to have fewer slots.
            if state.playhead.is_some() || state.demo.is_some() { 0 } else { state.queue().len() }
        };
        let chips = [
            (hidden > 0).then(|| ("more-islands", format!("+{hidden} more"), "Every agent is on the Agents page")),
            (waiting > 0).then(|| {
                ("waiting-islands", format!("{waiting} waiting for a slot"), "Each starts when another agent finishes")
            }),
        ];
        let chips = chips.into_iter().flatten();
        // A narrow pane keeps its room for the tree: the chat beside it says the same.
        let chosen = if window.viewport_size().width > px(1100.) { self.chosen(p, cx) } else { None };
        let scene = canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let bounds = self.bounds.get();
        let kept = self
            .picture
            .as_ref()
            .filter(|kept| kept.bounds == bounds && kept.colours == colours && kept.only == only && kept.spot == spot);
        let painting = kept.map(|kept| kept.painting.clone()).unwrap_or_else(|| {
            let shapes = Shapes::tree(bounds, &colours);
            let faces = self.voxels.drawn().iter().filter_map(|face| {
                let tone = shapes.tone(&face.tone)?;
                let fades = only.is_some_and(|only| face.leaf.is_none() || face.tone.role != only);
                let limb = if face.limb == u16::MAX { 0 } else { face.limb as usize };
                let back = if spot.0 == Some(limb) { 0.0 } else { spot.1 as f32 / SPOT_STEPS * 0.7 };
                let share = if fades { 0.78 } else { back };
                Some((face.corners, if share > 0.0 { mix(tone, p.bg, share) } else { tone }))
            });
            let faces = faces.collect::<Vec<_>>();
            // Through a see-through window nothing can be painted over.
            let ground = Palette::sheer(p.bg, cx);
            let ground = (ground.a >= 1.0).then_some(ground);
            self.album.picture(&faces, bounds, window.scale_factor(), ground, cx)
        });
        self.picture = Some(Picture { only, spot, bounds, colours, painting: painting.clone() });
        let tree = div()
            .id("grove")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.drag = Some(Drag { from: event.position, last: event.position, moved: false });
                }),
            )
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if *over {
                    return;
                }
                let Some(hover) = this.hover.take() else { return };
                if let Some(limb) = hover.limb.and_then(|ix| this.limbs.get(ix)) {
                    this.state.update(cx, |state, cx| state.point_away(&limb.id, cx));
                }
                cx.notify();
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let by = f32::from(event.delta.pixel_delta(px(20.)).y);
                let at = this.local(event.position);
                tree::zoom_at(&mut this.camera, at, (by * 0.004).exp(), (18.0, 700.0));
                this.free = true;
                cx.notify();
            }))
            .child(scene)
            .child(painting.show())
            .children(self.tags(p, cx))
            .children(self.hover.as_ref().map(|hover| {
                div()
                    .absolute()
                    .left(px((hover.at.x + 14.0).min((self.camera.viewport.x - 240.0).max(0.0))))
                    .top(px((hover.at.y + 16.0).min((self.camera.viewport.y - 36.0).max(0.0))))
                    .max_w(px(320.))
                    .px_2()
                    .py_1()
                    .rounded(p.corners.normal)
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.lifted)
                    .text_xs()
                    .truncate()
                    .child(hover.text.clone())
            }))
            .child(h_flex().absolute().left_3().bottom_3().gap_2().children(chips.map(|(id, text, tip)| {
                div()
                    .id(id)
                    .role(gpui_kit::Role::Button)
                    .aria_label(SharedString::from(text.clone()))
                    .tab_index(0)
                    .occlude()
                    .px_2()
                    .py_1()
                    .rounded(p.corners.normal)
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .text_xs()
                    .cursor_pointer()
                    .hover(|chip| chip.bg(p.lifted))
                    .focus_visible(|chip| chip.bg(p.lifted))
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                    .child(SharedString::from(text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.show(Stage::Fleet, cx));
                    }))
            })));
        v_flex().size_full().child(h_flex().flex_1().min_h_0().items_stretch().child(tree).children(chosen)).child(foot)
    }
}

#[cfg(test)]
mod tests {
    use super::keep_apart;

    #[test]
    fn names_step_back_for_more_important_ones_only_where_they_meet() {
        let row = |left: f32, top: f32| [left, top, left + 100.0, top + 40.0];
        let boxes = [(3, row(0.0, 0.0)), (1, row(60.0, 10.0)), (2, row(120.0, 30.0)), (4, row(-60.0, 38.0))];
        // The second is the most important. The third meets it and hides, which leaves the last free.
        assert_eq!(keep_apart(&boxes), [true, false, true, false]);
        assert_eq!(keep_apart(&[(1, row(0.0, 0.0)), (2, row(98.0, 0.0))]), [false, false], "a touch is fine");
        assert!(keep_apart::<u8>(&[]).is_empty());
    }
}
