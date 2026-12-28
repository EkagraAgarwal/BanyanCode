//! The living banyan: the open session as a tree that grows while its agents work.

use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::Instant;

use banyan_client::{Change, Id, Message, MessageBody, Millis, Outcome, Part, RunState, ToolKind, ToolPart, ToolState};
use banyan_scene::anim::Follow;
use banyan_scene::camera::Camera;
use banyan_scene::math::{V2, v2, v3};
use banyan_scene::tree::{
    self, Facet, Growth, LeafInput, LimbInput, MAX_LEAVES, Neighbour, Role, Sapling, Tag, Tree, Voxels, saplings,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent,
    SharedString, Subscription, Window, canvas, div, px,
};
use rustc_hash::{FxHashMap, FxHasher};

use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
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
    /// The session moved on since the tree was built. Rebuilt with the next frame, however many events came.
    stale: bool,
    /// The message each agent writes now, by what the tree shows of it.
    writing: FxHashMap<Id, (Id, u64)>,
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
                Signal::Playhead | Signal::Focus => this.touch(cx),
                Signal::Store(change) if this.concerns(change, cx) => this.touch(cx),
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
            stale: true,
            writing: FxHashMap::default(),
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
        self.writing.clear();
        self.touch(cx);
    }

    fn touch(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    /// Whether a change can alter the tree. Most events only add words to a message.
    fn concerns(&mut self, change: &Change, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        match change {
            Change::Message { session, message } => {
                // New agents arrive as a change of the sessions, so a list still waiting to be rebuilt loses nothing.
                if !self.limbs.iter().any(|limb| limb.id == *session) {
                    return false;
                }
                let Some(known) = state.store.transcript(session).and_then(|known| known.get(message)) else {
                    return false;
                };
                let next = (message.clone(), imprint(known));
                self.writing.insert(session.clone(), next.clone()) != Some(next)
            }
            Change::Transcript(session) => {
                self.writing.remove(session);
                self.limbs.iter().any(|limb| limb.id == *session)
            }
            Change::Sessions | Change::Session(_) | Change::Permissions | Change::Forms => true,
            Change::Inbox(_) | Change::Catalog | Change::Files | Change::Rpc { .. } => false,
        }
    }

    fn sync(&mut self, cx: &Context<Self>) {
        let state = self.state.read(cx);
        let family = state.family();
        let moment = state.playhead;
        let seconds = |at: Millis| ((at - self.zero) / 1000.0).max(-90_000.0) as f32;
        let places: FxHashMap<&Id, usize> = family.iter().enumerate().map(|(ix, id)| (id, ix)).collect();
        let mut limbs = Vec::with_capacity(family.len().max(1));
        let mut twigs = Vec::with_capacity(family.len());
        let mut notes = Vec::with_capacity(family.len());
        for (ix, id) in family.iter().enumerate() {
            let Some(session) = state.store.session(id) else { continue };
            let messages = state.store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
            let asks = moment.is_none()
                && (state.store.permissions.iter().any(|ask| ask.session == *id)
                    || state.store.forms.iter().any(|form| form.session == *id));
            let work = Work::of(session.run, session.info.outcome, messages, moment, ix == 0, asks);
            twigs.push((messages, moment.is_none() && session.run.is_live()));
            let mut last: Option<&ToolPart> = None;
            let mut calls = 0;
            for tool in messages.iter().flat_map(tools) {
                if moment.is_none_or(|moment| tool.time.created <= moment) {
                    last = Some(tool);
                    calls += 1;
                }
            }
            let created = session.info.time.created;
            limbs.push(LimbInput {
                id: id.to_string(),
                parent: session.info.parent.as_ref().and_then(|parent| places.get(parent).copied()),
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
        // The tree shows the last ones only, and a long session has many thousands.
        let mut leaves: Vec<LeafInput> = twigs
            .iter()
            .enumerate()
            .rev()
            .flat_map(|(limb, (messages, live))| {
                messages.iter().rev().flat_map(|message| tools(message).rev()).map(move |tool| (limb, *live, tool))
            })
            .take(MAX_LEAVES)
            .map(|(limb, live, tool)| LeafInput {
                key: tool.id.clone(),
                limb,
                role: role_of(ToolKind::of(&tool.name)),
                born: seconds(tool.time.created),
                failed: matches!(tool.state, ToolState::Error { .. }),
                live: live && tool.state.is_live(),
            })
            .collect();
        leaves.reverse();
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
    }

    /// Advances the camera and the wind, and works out this frame's picture.
    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.stale) {
            self.sync(cx);
        }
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
        if let Some((limb, key)) = face.and_then(|face| Some((face.limb, self.tree.leaf_key(face.leaf?)?))) {
            let id = &self.limbs.get(limb as usize)?.id;
            let tool = state.store.transcript(id)?.messages.iter().rev().flat_map(tools).find(|tool| tool.id == key)?;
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
        self.tags
            .iter()
            .filter(|tag| tag.alpha > 0.02)
            .filter_map(|tag| Some((tag, self.limbs.get(tag.limb)?)))
            .map(|(tag, limb)| {
                let beside = if tag.side > 0.0 { tag.anchor.x + 14.0 } else { tag.anchor.x - 14.0 - TAG_WIDTH };
                let selected = focus.as_ref() == Some(&limb.id);
                let dot = match limb.state {
                    Growth::Growing => p.lime,
                    Growth::Waiting => p.amber,
                    Growth::Failed => p.coral,
                    Growth::Done | Growth::Resting => p.moss,
                };
                let id = limb.id.clone();
                v_flex()
                    .id(SharedString::from(format!("limb-{}", limb.id)))
                    .absolute()
                    .left(px(beside.clamp(8.0, (width - TAG_WIDTH - 8.0).max(8.0))))
                    .top(px((tag.anchor.y - TAG_HEIGHT / 2.0).clamp(8.0, (height - TAG_HEIGHT - 8.0).max(8.0))))
                    .w(px(TAG_WIDTH))
                    .h(px(TAG_HEIGHT))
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
                        h_flex().gap_1p5().child(div().size(px(6.)).flex_none().rounded_full().bg(dot)).child(
                            div().min_w_0().truncate().text_size(px(13.)).font_medium().child(limb.name.clone()),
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

/// How far an agent was at a moment.
struct Work {
    growth: Growth,
    ended: Option<Millis>,
}

impl Work {
    fn of(
        run: RunState,
        outcome: Option<Outcome>,
        messages: &[Message],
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

fn tools(message: &Message) -> impl DoubleEndedIterator<Item = &ToolPart> {
    let content = match &message.body {
        MessageBody::Assistant(assistant) => assistant.content.as_slice(),
        _ => &[],
    };
    content.iter().filter_map(|part| match part {
        Part::Tool(tool) => Some(tool),
        _ => None,
    })
}

/// Everything the tree reads from one message, as one number. Words an agent writes are not part of it.
fn imprint(message: &Message) -> u64 {
    let mut hasher = FxHasher::default();
    (message.time.created.to_bits(), message.time.completed.map(f64::to_bits)).hash(&mut hasher);
    for tool in tools(message) {
        // The name and target of a call are settled once it runs, so the state stands for them.
        (&tool.id, std::mem::discriminant(&tool.state)).hash(&mut hasher);
    }
    hasher.finish()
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
                    .max_w(px(320.))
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

#[cfg(all(test, feature = "driver"))]
mod tests {
    use std::sync::Arc;

    use banyan_client::Event;
    use gpui_kit::{TestAppContext, WindowHandle};
    use serde_json::{Value, json};

    use super::*;
    use crate::state::{Source, Stage};

    fn open(cx: &mut TestAppContext) -> (Entity<AppState>, Id, WindowHandle<Grove>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Settings::parse(r#"{"effects":{"motion":false}}"#, false));
        });
        let state = cx.update(|cx| cx.new(|cx| AppState::new(Source::Demo, cx)));
        let id = state.read_with(cx, |state, _| state.active.clone()).unwrap();
        let grove = cx.add_window(|window, cx| Grove::new(state.clone(), window, cx));
        cx.run_until_parked();
        (state, id, grove)
    }

    fn tell(state: &Entity<AppState>, kind: &str, data: Value, cx: &mut TestAppContext) {
        let event =
            Event { id: "evt_t".into(), kind: kind.into(), created: now(), data: Arc::new(data), location: None };
        state.update(cx, |state, cx| state.apply(&event, cx));
    }

    #[gpui_kit::test]
    fn words_do_not_touch_the_tree_and_a_tool_call_does(cx: &mut TestAppContext) {
        let (state, id, grove) = open(cx);
        let stale = |cx: &mut TestAppContext| grove.update(cx, |grove, _, _| std::mem::take(&mut grove.stale)).unwrap();
        cx.skip_drawing();
        let part = |more: Value| {
            let mut data = json!({ "sessionID": id, "assistantMessageID": "msg_t", "ordinal": 0 });
            data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            data
        };
        tell(&state, "session.step.started", part(json!({ "agent": "build" })), cx);
        tell(&state, "session.text.started", part(json!({})), cx);
        tell(&state, "session.text.delta", part(json!({ "delta": "a" })), cx);
        assert!(stale(cx));
        tell(&state, "session.text.delta", part(json!({ "delta": "b" })), cx);
        assert!(!stale(cx));
        tell(&state, "session.tool.input.started", part(json!({ "id": "call", "name": "read" })), cx);
        assert!(stale(cx));
        tell(&state, "session.tool.input.delta", part(json!({ "id": "call", "delta": "{" })), cx);
        assert!(!stale(cx));
        tell(&state, "session.tool.called", part(json!({ "id": "call", "input": { "path": "a.rs" } })), cx);
        assert!(stale(cx));
    }

    #[gpui_kit::test]
    fn the_next_frame_shows_what_came_while_nothing_was_drawn(cx: &mut TestAppContext) {
        let (state, id, grove) = open(cx);
        state.update(cx, |state, cx| state.show(Stage::Map, cx));
        let title = |cx: &mut TestAppContext| grove.update(cx, |grove, _, _| grove.limbs[0].name.clone()).unwrap();
        tell(&state, "session.renamed", json!({ "sessionID": id, "title": "Another name" }), cx);
        grove.update(cx, |grove, window, cx| grove.step(window, cx)).unwrap();
        assert_eq!(title(cx), "Another name");
    }
}
