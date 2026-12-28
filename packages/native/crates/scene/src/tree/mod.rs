//! The living banyan: one session as a tree of cubes.
//!
//! The lead agent is the trunk. Every subagent is a limb, every tool call a coloured cube in its
//! canopy. When a subagent finishes, its limb drops an aerial root, the way a real banyan props
//! itself up.
//!
//! [`Tree`] holds the shape and only changes when the session does. [`Voxels`] turns it into cube
//! faces for one moment and one camera.

mod habit;
mod land;
mod look;
mod marks;
mod shape;
mod voxel;

pub use look::{Detail, Ground, Hue, Look, Season, Species};
pub use marks::{Neighbour, Sapling, Tag, saplings};
pub use shape::Tree;
pub use voxel::{Facet, Tone, VoxelFrame, Voxels, orbit, pan, zoom_at};

/// What a limb's agent is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Growth {
    /// Working now: sap runs through the wood.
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
    /// Top of the island.
    Grass,
    /// Sides of the island.
    Soil,
    /// A colour of the look, see [`Look`].
    Look(Hue),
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
    /// Still running.
    pub live: bool,
}
