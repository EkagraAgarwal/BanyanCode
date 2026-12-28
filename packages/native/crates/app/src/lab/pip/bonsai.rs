//! One session's voxel tree, small enough for the corner of the screen.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use banyan_client::lab::pip::{Ask, Glance};
use banyan_client::store::Store;
use banyan_client::{Id, MessageBody, Millis, Outcome, Part, RunState, ToolKind, ToolState};
use banyan_scene::anim::Follow;
use banyan_scene::camera::Camera;
use banyan_scene::math::{v2, v3};
use banyan_scene::tree::{Growth, LeafInput, LimbInput, Role, Tree, Voxels};
use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Context, Entity, MouseButton, MouseMoveEvent, Pixels, Subscription, Window, canvas, div, px};

use super::watch::Watch;
use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::now;
use crate::theme::Palette;

pub struct Bonsai {
    watch: Entity<Watch>,
    root: Option<Id>,
    tree: Tree,
    voxels: Voxels,
    camera: Camera,
    zero: Millis,
    working: bool,
    wind: Follow,
    last: Instant,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    stale: bool,
    fresh: bool,
    _subscription: Subscription,
}

impl Bonsai {
    pub fn new(watch: Entity<Watch>, cx: &mut Context<Self>) -> Self {
        Self {
            root: None,
            tree: Tree::new(0.0),
            voxels: Voxels::default(),
            camera: Camera::new(v3(0.0, 2.4, 0.0), 40.0),
            zero: now(),
            working: false,
            wind: Follow::at(0.0),
            last: Instant::now(),
            bounds: Rc::default(),
            stale: true,
            fresh: true,
            _subscription: cx.observe(&watch, |bonsai, _, cx| {
                bonsai.stale = true;
                cx.notify();
            }),
            watch,
        }
    }

    fn sync(&mut self, cx: &Context<Self>) {
        let watch = self.watch.read(cx);
        if self.root != watch.glance.root {
            self.root = watch.glance.root.clone();
            self.zero = now();
            self.tree = Tree::new(0.0);
            self.fresh = true;
        }
        let (limbs, leaves) = grow(&watch.state.read(cx).store, &watch.family, &watch.glance, self.zero);
        self.working = limbs.iter().any(|limb| limb.state == Growth::Growing);
        self.tree.sync(&limbs, &leaves);
        self.stale = false;
    }

    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stale {
            self.sync(cx);
        }
        let effects = Settings::get(cx).effects;
        let time = ((now() - self.zero) / 1000.0) as f32;
        // The small window draws a few frames a second, so a longer pause than usual still counts as time.
        let dt = self.last.elapsed().as_secs_f32().min(0.12);
        self.last = Instant::now();
        self.wind.target = if effects.motion && self.working { 1.0 } else { 0.0 };
        let calming = self.wind.step(dt, 1.5);

        let size = self.bounds.get().size;
        self.camera.viewport = v2(f32::from(size.width).max(1.0), f32::from(size.height).max(1.0));
        if !effects.three_d {
            self.camera.yaw.snap(0.0);
        }
        self.voxels.sync(&self.tree);
        let (reach, low, high) = self.voxels.extent();
        let room = v2((self.camera.viewport.x - 12.0).max(40.0), (self.camera.viewport.y - 10.0).max(40.0));
        self.camera.zoom.target = (room.x / (reach * 1.8)).min(room.y / ((high - low + 0.9) * 0.9));
        self.camera.look_at(v3(0.0, (low + high) * 0.5, 0.0));
        let mut moving = self.camera.step(if self.fresh || !effects.motion { 10.0 } else { dt });
        self.fresh = size.width <= px(1.0);
        if effects.three_d {
            self.camera.yaw.snap(self.camera.yaw.value + dt * 0.05 * self.wind.value);
        }
        let alive = effects.motion && (self.working || self.wind.value > 0.0);
        moving |= self.voxels.facets(&self.tree, time, &self.camera, alive).moving;
        moving |= calming || self.wind.value > 0.0;
        if moving && effects.motion {
            window.request_animation_frame();
        }
    }

    /// The agent whose wood or leaf is at a place of the window.
    fn agent_at(&self, at: gpui_kit::Point<Pixels>, cx: &Context<Self>) -> Option<Id> {
        let origin = self.bounds.get().origin;
        let face = self.voxels.hit(v2(f32::from(at.x - origin.x), f32::from(at.y - origin.y)))?;
        self.watch.read(cx).family.get(face.limb as usize).cloned()
    }
}

/// The session as the tree wants it. Limbs keep the order of `family`.
fn grow(store: &Store, family: &[Id], glance: &Glance, zero: Millis) -> (Vec<LimbInput>, Vec<LeafInput>) {
    let seconds = |at: Millis| ((at - zero) / 1000.0).max(-90_000.0) as f32;
    let mut limbs = Vec::with_capacity(family.len().max(1));
    let mut leaves = Vec::new();
    for (ix, id) in family.iter().enumerate() {
        let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
        let session = store.session(id);
        let live = session.is_some_and(|session| session.run.is_live());
        let failed = session
            .is_some_and(|session| session.run == RunState::Failed || session.info.outcome == Some(Outcome::Failed));
        let state = if glance.asks.iter().map(Ask::session).any(|asking| asking == id) {
            Growth::Waiting
        } else if live {
            Growth::Growing
        } else if failed {
            Growth::Failed
        } else if ix == 0 {
            Growth::Resting
        } else {
            Growth::Done
        };
        let finished = messages.iter().rev().find_map(|message| message.time.completed);
        limbs.push(LimbInput {
            id: id.to_string(),
            parent: session
                .and_then(|session| session.info.parent.as_ref())
                .and_then(|parent| family.iter().position(|one| one == parent)),
            born: seconds(session.map_or(zero, |session| session.info.time.created)),
            ended: finished.filter(|_| matches!(state, Growth::Done | Growth::Failed | Growth::Resting)).map(seconds),
            state,
        });
        let parts = messages.iter().flat_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => assistant.content.as_slice(),
            _ => &[],
        });
        leaves.extend(parts.filter_map(|part| match part {
            Part::Tool(tool) => Some(LeafInput {
                key: tool.id.clone(),
                limb: ix,
                role: role_of(ToolKind::of(&tool.name)),
                born: seconds(tool.time.created),
                failed: matches!(tool.state, ToolState::Error { .. }),
                live: live && tool.state.is_live(),
            }),
            _ => None,
        }));
    }
    if limbs.is_empty() {
        limbs.push(LimbInput { id: "seed".into(), parent: None, born: -10.0, ended: None, state: Growth::Resting });
    }
    (limbs, leaves)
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

impl Render for Bonsai {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step(window, cx);
        let p = Palette::of(cx);
        let (known, this) = (self.bounds.clone(), cx.entity());
        let bonsai = this.clone();
        div()
            .id("bonsai")
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_move(cx.listener(|bonsai, event: &MouseMoveEvent, _, cx| {
                let agent = bonsai.agent_at(event.position, cx);
                bonsai.watch.update(cx, |watch, cx| watch.point_at(agent, cx));
            }))
            .on_hover(cx.listener(|bonsai, on: &bool, _, cx| {
                if !on {
                    bonsai.watch.update(cx, |watch, cx| watch.point_at(None, cx));
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|bonsai, event: &gpui_kit::MouseUpEvent, _, cx| {
                    let agent = bonsai.agent_at(event.position, cx).or_else(|| bonsai.root.clone());
                    bonsai.watch.update(cx, |watch, cx| watch.open_in_main(agent, cx));
                }),
            )
            .child(
                canvas(
                    move |bounds, window, _| {
                        if known.replace(bounds) != bounds {
                            window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                        }
                    },
                    move |bounds, _, window, cx| {
                        let mut shapes = Shapes::new(bounds.origin, p);
                        bonsai.read(cx).voxels.drawn().iter().for_each(|facet| shapes.facet(facet));
                        shapes.paint(window);
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}
