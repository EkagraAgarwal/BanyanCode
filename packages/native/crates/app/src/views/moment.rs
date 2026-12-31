//! The tree as it was at another moment, as a small picture: what the pointer shows on the timeline.
//!
//! The picture is drawn on a background thread, one at a time. While the pointer moves on, the card keeps the last
//! one, and moments that look the same share it.

use std::sync::Arc;

use banyan_client::store::Store;
use banyan_client::{MessageBody, Millis, Outcome, Part, ToolKind, ToolState};
use banyan_scene::tree::{Growth, LeafInput, LimbInput, Shape};
use gpui_kit::{AppContext, Context, Entity, RenderImage, Task};
use image::Frame;

use super::fleet::portrait::{self, Scene};
use super::grove::{Work, role_of};
use crate::settings::{Settings, TreeShape};
use crate::state::{AppState, finished_earlier};
use crate::theme::{Palette, SceneColours};

/// The picture's size in the card.
pub const SIZE: (f32, f32) = (240.0, 150.0);

/// Grown long ago, and not grown yet, on the clock of a picture, which stands at 0.
const LONG_AGO: f32 = -1000.0;
const LATER: f32 = 1000.0;

pub struct Moment {
    state: Entity<AppState>,
    at: Option<Millis>,
    drawn: Option<(Scene, Arc<RenderImage>)>,
    drawing: Option<Task<()>>,
}

impl Moment {
    pub fn new(state: Entity<AppState>) -> Self {
        Self { state, at: None, drawn: None, drawing: None }
    }

    /// The newest picture there is, and what it shows in words.
    pub fn seen(&self) -> Option<(Arc<RenderImage>, String)> {
        let (scene, picture) = self.drawn.as_ref()?;
        Some((picture.clone(), said(scene)))
    }

    /// Looks at a moment, or at none, which lets go of the picture.
    pub fn look(&mut self, at: Option<Millis>, cx: &mut Context<Self>) {
        self.at = at;
        if at.is_some() {
            return self.draw(cx);
        }
        self.drawing = None;
        if let Some((_, old)) = self.drawn.take() {
            cx.drop_image(old, None);
        }
    }

    fn draw(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.at.filter(|_| self.drawing.is_none()) else { return };
        let effects = Settings::get(cx).effects;
        let state = self.state.read(cx);
        let family = state.family();
        let shape = match effects.tree_shape {
            TreeShape::Banyan => Shape::Banyan,
            TreeShape::Layered => Shape::Layered,
        };
        let colours = SceneColours::for_choice(effects.tree_colours, &Palette::of(cx));
        let Some(scene) = scene(&state.store, &family, at, shape, colours) else { return };
        if self.drawn.as_ref().is_some_and(|(known, _)| *known == scene) {
            return;
        }
        self.drawing = Some(cx.spawn(async move |this, cx| {
            let (scene, picture) = cx
                .background_spawn(async move {
                    let picture = portrait::draw_scene(&scene, SIZE);
                    (scene, picture)
                })
                .await;
            this.update(cx, |this, cx| {
                this.drawing = None;
                let picture = Arc::new(RenderImage::new(vec![Frame::new(picture)]));
                if let Some((_, old)) = this.drawn.replace((scene, picture)) {
                    cx.drop_image(old, None);
                }
                cx.notify();
                // The pointer may have moved on meanwhile.
                this.draw(cx);
            })
            .ok();
        }));
    }
}

/// The open session's agents and their steps as they were. Those still to come keep their place, unseen, so that
/// the picture stands still while the pointer moves.
fn scene(
    store: &Store,
    family: &[banyan_client::Id],
    at: Millis,
    shape: Shape,
    colours: SceneColours,
) -> Option<Scene> {
    let earlier = finished_earlier(store, family, at);
    let family: Vec<_> = family.iter().filter(|id| !earlier.contains(*id)).collect();
    let (mut limbs, mut leaves) = (Vec::with_capacity(family.len()), Vec::new());
    let mut bloom = false;
    for (ix, id) in family.iter().enumerate() {
        let session = store.session(id)?;
        let messages = store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
        let work = Work::of(session.run, session.info.outcome, messages, Some(at), ix == 0, false);
        let here = session.info.time.created <= at || ix == 0;
        let steps = messages.iter().filter_map(|message| match &message.body {
            MessageBody::Assistant(assistant) => Some(assistant.content.iter()),
            _ => None,
        });
        for part in steps.flatten() {
            let Part::Tool(tool) = part else { continue };
            if tool.time.created > at {
                continue;
            }
            leaves.push(LeafInput {
                key: tool.id.clone(),
                limb: ix,
                role: role_of(ToolKind::of(&tool.name)),
                born: LONG_AGO,
                failed: matches!(tool.state, ToolState::Error { .. }),
                live: false,
            });
        }
        if ix == 0 {
            let finished = messages.iter().rev().find_map(|message| message.time.completed);
            bloom = !leaves.is_empty()
                && session.info.outcome == Some(Outcome::Succeeded)
                && finished.is_some_and(|finished| finished <= at);
        }
        bloom &= !here || !matches!(work.growth, Growth::Growing | Growth::Waiting);
        let parent = session.info.parent.as_ref();
        limbs.push(LimbInput {
            id: id.to_string(),
            parent: parent.map(|parent| family.iter().position(|one| *one == parent).unwrap_or_default()),
            born: if here { LONG_AGO } else { LATER },
            ended: None,
            state: if here { work.growth } else { Growth::Resting },
        });
    }
    (!limbs.is_empty()).then_some(Scene { limbs, leaves, shape, colours, bloom, now: 0.0, whole: LATER * 2.0 })
}

/// "3 agents, 2 working, 14 steps"
fn said(scene: &Scene) -> String {
    let count = |many: usize, one: &str| format!("{many} {one}{}", if many == 1 { "" } else { "s" });
    let agents = || scene.limbs.iter().skip(1).filter(|limb| limb.born <= scene.now);
    let who = match agents().count() {
        0 => "Lead alone".to_owned(),
        many => count(many, "agent"),
    };
    let working = match agents().filter(|limb| limb.state == Growth::Growing).count() {
        0 => String::new(),
        many => format!(", {many} working"),
    };
    format!("{who}{working}, {}", count(scene.leaves.len(), "step"))
}

#[cfg(test)]
mod tests {
    use banyan_client::demo;

    use super::*;

    #[test]
    fn a_moment_shows_who_was_there_and_what_was_done() {
        let seed = demo::seed(1_788_000_000_000.0);
        let mut store = Store::default();
        store.set_sessions(seed.sessions.clone());
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        let family = store.family(&seed.active);
        let look = |at| scene(&store, &family, at, Shape::Banyan, SceneColours::deep_forest()).unwrap();
        let start = store.session(&family[0]).unwrap().info.time.created;
        let (first, last) = (look(start), look(f64::MAX));
        assert!(first.leaves.is_empty());
        assert_eq!(first.limbs.len(), last.limbs.len(), "agents to come keep their place");
        let there = |scene: &Scene| scene.limbs.iter().filter(|limb| limb.born <= scene.now).count();
        assert_eq!(there(&first), 1);
        assert_eq!(there(&last), family.len());
        assert!(said(&first).starts_with("Lead alone"), "{}", said(&first));
        assert!(!last.leaves.is_empty());
        // The two pictures have the same scale: what is in the first is in the same place in the last.
        let (small, large) = (portrait::draw_scene(&first, SIZE), portrait::draw_scene(&last, SIZE));
        let filled = |picture: &image::RgbaImage| picture.pixels().filter(|pixel| pixel.0[3] > 0).count();
        assert!(filled(&small) > 500 && filled(&small) < filled(&large), "{} {}", filled(&small), filled(&large));
    }
}
