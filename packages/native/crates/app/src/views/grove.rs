//! The living banyan: the open session as a tree that grows while its agents work.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use banyan_client::{Change, Id, MessageBody, Millis, Outcome, Part, RunState, ToolKind, ToolPart, ToolState};
use banyan_scene::anim::Follow;
use banyan_scene::camera::Camera;
use banyan_scene::math::{V2, v2, v3};
use banyan_scene::tree::{
    self, Facet, Growth, LeafInput, LimbInput, Neighbour, Role, Sapling, Tag, Tree, Voxels, saplings,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent,
    SharedString, Subscription, Window, canvas, div, px,
};

use crate::mark::{Cue, mark};
use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::{Palette, scaled};
use crate::words;

/// Sessions shown as small trees beside the open one.
const NEIGHBOURS: usize = 6;
const TAG_WIDTH: f32 = 176.0;
const TAG_HEIGHT: f32 = 44.0;

pub struct Grove {
    state: Entity<AppState>,
    tree: Tree,
    camera: Camera,
    /// Local time of second zero on the tree's clock. Small numbers keep animation smooth.
    zero: Millis,
    limbs: Vec<LimbNote>,
    neighbours: Vec<Neighbour>,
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
    /// The neighbours' cube faces, behind the tree's own.
    behind: Rc<Vec<Facet>>,
    saplings: Vec<Sapling>,
    /// The camera has not been placed yet, so it must not fly in from nowhere.
    fresh: bool,
    _subscriptions: Vec<Subscription>,
}

/// What a limb's label says.
struct LimbNote {
    id: Id,
    name: SharedString,
    status: SharedString,
    state: Growth,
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
}

impl Grove {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active => this.replant(cx),
                Signal::Playhead | Signal::Focus => this.sync(cx),
                Signal::Store(Change::Inbox(_) | Change::Catalog) => {}
                Signal::Store(_) => this.sync(cx),
                _ => {}
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        let mut grove = Self {
            state,
            tree: Tree::new(0.0),
            camera: Camera::new(v3(0.0, 2.4, 0.0), 90.0),
            zero: now(),
            limbs: Vec::new(),
            neighbours: Vec::new(),
            wind: Follow::at(0.0),
            last: Instant::now(),
            bounds: Rc::default(),
            free: false,
            drag: None,
            hover: None,
            voxels: Voxels::default(),
            tags: Vec::new(),
            behind: Rc::default(),
            saplings: Vec::new(),
            fresh: true,
            _subscriptions: subscriptions,
        };
        grove.replant(cx);
        grove
    }

    /// Another session: a new tree grows out of the ground.
    fn replant(&mut self, cx: &mut Context<Self>) {
        self.zero = now();
        self.tree = Tree::new(0.0);
        self.free = false;
        self.hover = None;
        self.sync(cx);
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let family = state.family();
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
                }
            }
            let created = session.info.time.created;
            limbs.push(LimbInput {
                id: id.to_string(),
                parent: session.info.parent.as_ref().and_then(|parent| family.iter().position(|one| one == parent)),
                born: seconds(created),
                ended: work.ended.map(seconds),
                state: work.growth,
            });
            let name = session.info.title.clone().or_else(|| session.info.agent.clone());
            let status = match (work.growth, last) {
                (Growth::Waiting, _) => "Needs your answer".into(),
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
        self.neighbours = state
            .store
            .roots()
            .into_iter()
            .filter(|root| state.active.as_ref() != Some(&root.info.id))
            .take(NEIGHBOURS)
            .map(|root| Neighbour {
                id: root.info.id.to_string(),
                size: ((root.info.tokens.total() as f32 + 1.0).ln() / 15.0).clamp(0.35, 1.0),
                state: if root.run.is_live() { Growth::Growing } else { Growth::Resting },
            })
            .collect();
        self.tree.sync(&limbs, &leaves);
        self.limbs = notes;
        cx.notify();
    }

    /// Advances the camera and the wind, and works out this frame's picture.
    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let effects = Settings::get(cx).effects;
        let state = self.state.read(cx);
        let time = ((state.moment() - self.zero) / 1000.0) as f32;
        let dt = self.last.elapsed().as_secs_f32().min(0.05);
        self.last = Instant::now();

        let working = self.limbs.iter().any(|limb| limb.state == Growth::Growing);
        self.wind.target = if effects.motion && state.is_live() && working { 1.0 } else { 0.0 };
        let calming = self.wind.step(dt, 1.5);

        let size = self.bounds.get().size;
        self.camera.viewport = v2(f32::from(size.width).max(1.0), f32::from(size.height).max(1.0));
        if !effects.three_d {
            self.camera.yaw.target = 0.0;
            self.camera.pitch.target = 0.0;
        }
        self.voxels.sync(&self.tree);
        if !self.free {
            // Fits however the tree is turned. Labels may cover the tips of the limbs; a larger tree is worth more.
            let (reach, low, high) = self.voxels.extent();
            let side = if self.camera.viewport.x > 760.0 { 40.0 } else { 16.0 };
            let room = v2((self.camera.viewport.x - side * 2.0).max(60.0), (self.camera.viewport.y - 120.0).max(60.0));
            // The near edge of the island hangs lower than its middle.
            let height = high - low + 0.9;
            self.camera.zoom.target = (room.x / (reach * 1.8)).min(room.y / (height * 0.9)).min(170.0);
            self.camera.look_at(v3(0.0, (low + high) * 0.5, 0.0));
        }
        let mut moving = self.camera.step(if self.fresh || !effects.motion { 10.0 } else { dt });
        self.fresh = size.width <= px(1.0);
        let alive = effects.motion && (working || self.wind.value > 0.0);
        if effects.three_d && self.drag.is_none() {
            self.camera.yaw.snap(self.camera.yaw.value + dt * 0.05 * self.wind.value);
        }
        moving |= self.voxels.facets(&self.tree, time, &self.camera, alive).moving && state.is_live();
        self.tags = self.tree.tags(time, &self.camera);
        make_room(&mut self.tags, f32::from(scaled(TAG_HEIGHT, cx)));
        let neighbours = if effects.scenery { self.neighbours.as_slice() } else { &[] };
        let (behind, known) = saplings(neighbours, &self.camera);
        (self.behind, self.saplings) = (Rc::new(behind), known);
        moving |= calming || self.wind.value > 0.0;
        if moving && effects.motion && (working || window.is_window_active()) {
            window.request_animation_frame();
        }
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
            if Settings::get(cx).effects.three_d && !event.modifiers.shift {
                tree::orbit(&mut self.camera, by);
            } else {
                tree::pan(&mut self.camera, by);
                self.free = true;
            }
            self.hover = None;
            return cx.notify();
        }
        let hover = self.describe(at, cx).map(|text| Hover { at, text });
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
        let id = self.neighbour_at(at).filter(|_| face.is_none())?;
        let title = state.store.session(&id)?.info.title.clone();
        Some(title.unwrap_or_else(|| "Untitled session".into()).into())
    }

    fn neighbour_at(&self, at: V2) -> Option<Id> {
        self.saplings.iter().find(|one| one.at.distance(at) <= one.reach).map(|one| Id::from(one.id.as_str()))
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
        if face.is_none()
            && let Some(id) = self.neighbour_at(at)
        {
            return self.state.update(cx, |state, cx| state.open(id, cx));
        }
        let limb = face.and_then(|face| self.limbs.get(face.limb as usize)).map(|limb| limb.id.clone());
        self.state.update(cx, |state, cx| state.focus_on(limb, cx));
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.free = false;
        self.camera.yaw.target = 0.0;
        self.camera.pitch.target = 0.0;
        cx.notify();
    }

    fn tags(&self, p: Palette, cx: &mut Context<Self>) -> Vec<impl IntoElement + use<>> {
        let focus = self.state.read(cx).focus.clone();
        let (width, height) = (self.camera.viewport.x, self.camera.viewport.y);
        let (tag_width, tag_height) = (f32::from(scaled(TAG_WIDTH, cx)), f32::from(scaled(TAG_HEIGHT, cx)));
        // Two names fit side by side in a narrow window, as they do with normal text.
        let tag_width = tag_width.min(((width - 24.0) * 0.5).max(TAG_WIDTH));
        let name_size = scaled(13., cx);
        self.tags
            .iter()
            .filter(|tag| tag.alpha > 0.02)
            .filter_map(|tag| Some((tag, self.limbs.get(tag.limb)?)))
            .map(|(tag, limb)| {
                let beside = if tag.side > 0.0 { tag.anchor.x + 14.0 } else { tag.anchor.x - 14.0 - tag_width };
                let selected = focus.as_ref() == Some(&limb.id);
                let (cue, dot) = match limb.state {
                    Growth::Growing => (Cue::Working, p.lime),
                    Growth::Waiting => (Cue::Waiting, p.amber),
                    Growth::Failed => (Cue::Failed, p.coral),
                    Growth::Done | Growth::Resting => (Cue::Quiet, p.moss),
                };
                let id = limb.id.clone();
                v_flex()
                    .id(SharedString::from(format!("limb-{}", limb.id)))
                    .absolute()
                    .left(px(beside.clamp(8.0, (width - tag_width - 8.0).max(8.0))))
                    .top(px((tag.anchor.y - tag_height / 2.0).clamp(8.0, (height - tag_height - 8.0).max(8.0))))
                    .w(px(tag_width))
                    .h(px(tag_height))
                    .px_2()
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if selected { p.lime } else { p.line_strong })
                    .bg(p.raised)
                    .opacity(tag.alpha)
                    .cursor_pointer()
                    .hover(|tag| tag.bg(p.lifted))
                    .child(
                        h_flex().gap_1p5().child(mark(cue, 6., dot, cx)).child(
                            div().min_w_0().truncate().text_size(name_size).font_medium().child(limb.name.clone()),
                        ),
                    )
                    .child(div().truncate().text_xs().text_color(p.muted).child(limb.status.clone()))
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

    fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let effects = Settings::get(cx).effects;
        let toggle = |id: &'static str, icon: &'static str, on: bool, tip: &'static str| {
            Button::new(id).ghost().small().icon(Icon::empty().path(icon)).selected(on).tooltip(tip)
        };
        h_flex()
            .absolute()
            .right_3()
            .bottom_3()
            .gap_1()
            .child(
                toggle(
                    "tree-3d",
                    "icons/rotate-3d.svg",
                    effects.three_d,
                    "3D camera: drag to turn the tree, shift and drag to move it",
                )
                .on_click(|_, _, cx| Settings::change(cx, |s| s.effects.three_d = !s.effects.three_d)),
            )
            .child(
                toggle("tree-reset", "icons/maximize.svg", false, "Fit the whole tree")
                    .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
            )
    }
}

/// The tree spaces names for the normal text size. Larger text needs taller rows.
fn make_room(tags: &mut [Tag], height: f32) {
    if height <= TAG_HEIGHT {
        return;
    }
    let (row, near) = (height + 6.0, 190.0 * height / TAG_HEIGHT);
    for ix in 1..tags.len() {
        let (above, side) = (tags[ix - 1].anchor, tags[ix - 1].side);
        let tag = &mut tags[ix];
        if side == tag.side && (above.x - tag.anchor.x).abs() < near {
            tag.anchor.y = tag.anchor.y.max(above.y + row);
        }
    }
}

/// How far an agent was at a moment.
struct Work {
    growth: Growth,
    ended: Option<Millis>,
}

impl Work {
    fn of(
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

fn role_of(kind: ToolKind) -> Role {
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

impl Render for Grove {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step(window, cx);
        let p = Palette::of(cx);
        let (behind, known, this) = (self.behind.clone(), self.bounds.clone(), cx.entity());
        let grove = this.clone();
        let scene = canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            move |bounds, _, window, cx| {
                let mut shapes = Shapes::new(bounds.origin, p);
                behind.iter().chain(grove.read(cx).voxels.drawn()).for_each(|facet| shapes.facet(facet));
                shapes.paint(window);
            },
        )
        .absolute()
        .size_full();
        div()
            .id("grove")
            .relative()
            .size_full()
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
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let by = f32::from(event.delta.pixel_delta(px(20.)).y);
                let at = this.local(event.position);
                tree::zoom_at(&mut this.camera, at, (by * 0.004).exp(), (18.0, 700.0));
                this.free = true;
                cx.notify();
            }))
            .child(scene)
            .children(self.tags(p, cx))
            .children(self.hover.as_ref().map(|hover| {
                div()
                    .absolute()
                    .left(px((hover.at.x + 14.0).min((self.camera.viewport.x - 240.0).max(0.0))))
                    .top(px((hover.at.y + 16.0).min((self.camera.viewport.y - 36.0).max(0.0))))
                    .max_w(scaled(320., cx))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.lifted)
                    .text_xs()
                    .truncate()
                    .child(hover.text.clone())
            }))
            .child(self.controls(cx))
    }
}
