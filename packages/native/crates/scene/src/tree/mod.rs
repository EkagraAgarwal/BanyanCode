//! The living banyan: one session as a tree.
//!
//! The lead agent is the trunk. Every subagent is a limb, every tool call a
//! leaf. When a subagent finishes, its limb drops an aerial root and a run of
//! sap carries the result back into the trunk, the way a real banyan props up its canopy.
//!
//! [`Tree`] holds the shape and only changes when the session does. [`Tree::frame`]
//! turns it into flat drawing instructions for one moment and one camera.

mod frame;
mod shape;
mod voxel;

pub use frame::{Frame, Look, Neighbour, Sprite, Stroke, Tag, Tone};
pub use shape::Tree;
pub use voxel::{Facet, VoxelFrame, Voxels};

/// What a limb's agent is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Growth {
    /// Working now: sap runs and leaves fall.
    Growing,
    /// Needs an answer from the user.
    Waiting,
    #[default]
    Resting,
    Done,
    Failed,
}

/// Which colour a mark takes. The app maps roles to its palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Wood,
    WoodLight,
    Ground,
    /// Foliage that stands for nothing in particular.
    Foliage,
    Read,
    Search,
    Edit,
    Shell,
    Verify,
    Web,
    Agent,
    Sap,
    Attention,
    Error,
    /// Top of the voxel island.
    Grass,
    /// Sides of the voxel island.
    Soil,
}

/// One agent. `parent` is an index into the same slice; the first entry is the lead.
#[derive(Clone, Debug)]
pub struct LimbInput {
    pub id: String,
    pub parent: Option<usize>,
    /// Seconds on the app's clock. Older than now means already grown.
    pub born: f32,
    pub ended: Option<f32>,
    pub state: Growth,
}

/// One tool call.
#[derive(Clone, Debug)]
pub struct LeafInput {
    pub key: String,
    pub limb: usize,
    pub role: Role,
    pub born: f32,
    pub failed: bool,
    /// Still running: the leaf pulses.
    pub live: bool,
}
