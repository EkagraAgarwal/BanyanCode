//! One side of the comparison: its numbers and its tree at a moment of its own clock.

use std::cell::Cell;
use std::rc::Rc;

use banyan_client::lab::twins::Attempt;
use banyan_client::{Id, Millis, Outcome, ToolKind};
use banyan_scene::camera::Camera;
use banyan_scene::math::{V2, v2, v3};
use banyan_scene::tree::{Growth, LeafInput, LimbInput, Role, Tree, Voxels};
use gpui_kit::{Bounds, Pixels, Point};

pub struct Half {
    pub attempt: Attempt,
    pub voxels: Voxels,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub loaded: bool,
    camera: Camera,
    tree: Tree,
}

impl Default for Half {
    fn default() -> Self {
        Self {
            attempt: Attempt::default(),
            voxels: Voxels::default(),
            bounds: Rc::default(),
            loaded: false,
            camera: Camera::new(v3(0.0, 2.0, 0.0), 40.0),
            tree: Tree::new(-90_000.0),
        }
    }
}

impl Half {
    /// Another session or other steps.
    pub fn set(&mut self, attempt: Attempt, loaded: bool) {
        if self.attempt.id != attempt.id {
            self.tree = Tree::new(-90_000.0);
        }
        self.attempt = attempt;
        self.loaded = loaded;
    }

    /// Brings the tree to a moment. A run that has ended keeps its end.
    pub fn seek(&mut self, moment: Millis) {
        let seconds = |at: Millis| (at / 1000.0) as f32;
        let attempt = &self.attempt;
        let over = moment >= attempt.total;
        let limbs = attempt.agents.iter().enumerate().map(|(ix, agent)| {
            let ended = agent.ended.filter(|ended| *ended <= moment && (ix > 0 || over));
            let failed = agent.failed || (ix == 0 && attempt.outcome == Some(Outcome::Failed));
            let state = match ended {
                None if ix == 0 && over && !attempt.running => Growth::Resting,
                None => Growth::Growing,
                Some(_) if failed => Growth::Failed,
                Some(_) if ix == 0 => Growth::Resting,
                Some(_) => Growth::Done,
            };
            LimbInput {
                id: agent.id.to_string(),
                parent: agent.parent,
                // Whole seconds before its first step the wood is there, so a leaf never hangs in the air.
                born: seconds(agent.born) - 1.0,
                ended: ended.map(seconds),
                state,
            }
        });
        let leaves = attempt.steps.iter().map(|step| LeafInput {
            key: step.key.clone(),
            limb: step.agent,
            role: role_of(step.kind),
            born: seconds(step.at),
            failed: step.failed,
            live: false,
        });
        let mut limbs: Vec<LimbInput> = limbs.collect();
        if limbs.is_empty() {
            limbs.push(LimbInput { id: "seed".into(), parent: None, born: -10.0, ended: None, state: Growth::Resting });
        }
        self.tree.sync(&limbs, &leaves.collect::<Vec<_>>());
        self.voxels.sync(&self.tree);
    }

    /// Reach, lowest and highest point of the whole tree, at any moment of the run.
    pub fn extent(&self) -> (f32, f32, f32) {
        self.voxels.extent()
    }

    pub fn room(&self) -> V2 {
        let size = self.bounds.get().size;
        v2(f32::from(size.width).max(1.0), f32::from(size.height).max(1.0))
    }

    /// Works out the picture with the camera both sides share.
    pub fn draw(&mut self, moment: Millis, zoom: f32, middle: f32, turn: (f32, f32), motion: bool) -> bool {
        self.camera.viewport = self.room();
        self.camera.zoom.snap(zoom);
        self.camera.yaw.snap(turn.0);
        self.camera.pitch.snap(turn.1);
        self.camera.look_at(v3(0.0, middle, 0.0));
        self.camera.step(10.0);
        // Pieces grow in for a moment, so the very end is drawn a little after it.
        let time = (moment.min(self.attempt.total) / 1000.0) as f32 + if motion { 0.0 } else { 0.5 };
        self.voxels.facets(&self.tree, time, &self.camera, motion).moving
    }

    pub fn agent_at(&self, at: Point<Pixels>) -> Option<Id> {
        let origin = self.bounds.get().origin;
        let face = self.voxels.hit(v2(f32::from(at.x - origin.x), f32::from(at.y - origin.y)))?;
        self.attempt.agents.get(face.limb as usize).map(|agent| agent.id.clone())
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
