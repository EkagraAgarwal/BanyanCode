//! The living banyan: one session as a tree of cubes.
//!
//! The lead agent is the trunk. Every subagent is a limb, every tool call a coloured cube in its
//! canopy. When a subagent finishes, its limb drops an aerial root, the way a real banyan props
//! itself up.
//!
//! [`Tree`] holds the shape and only changes when the session does. [`Voxels`] turns it into cube
//! faces for one moment and one camera.

mod marks;
mod shape;
mod voxel;
mod water;

pub use marks::Tag;
pub use shape::Tree;
pub use voxel::{Facet, RESTING, Tone, VoxelFrame, Voxels, orbit, pan, zoom_at};

/// Which tree the lead and each subagent gets. The grove's "Tree shape" setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    /// Wide banyan: fluted trunk, two rings of limbs, lobed canopy.
    #[default]
    Banyan,
    /// Stacked pads on a straight trunk, one crown per layer.
    Layered,
}

/// What a limb's agent is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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
    /// Grey stone in the soil and as rocks.
    Stone,
    /// Pale rim around the pond.
    Sand,
    /// Dry grass on a failed agent's island.
    Dry,
    /// Pond, stream and waterfall. Its tones shift with the flow, see `water`.
    Water,
    /// A small flower cube on the grass. `pick` chooses among three colours.
    Flower,
    /// Blue packets and lamps that show an agent is working.
    Signal,
    /// The little figure standing on a subagent island.
    Worker,
    /// Small perch bird on a branch.
    Bird,
    /// Fox standing on the lead island.
    Fox,
    /// Rabbit on a subagent's island.
    Rabbit,
    /// Turtle by the pond.
    Turtle,
    /// One cube in the pond.
    Fish,
}

impl Role {
    /// Decorative animals; they never count as island, state or extent.
    pub fn is_animal(self) -> bool {
        matches!(self, Self::Bird | Self::Fox | Self::Rabbit | Self::Turtle | Self::Fish)
    }
}

/// One agent. `parent` is an index into the same slice; the first entry is the lead.
#[derive(Clone, Debug, PartialEq)]
pub struct LimbInput {
    pub id: String,
    pub parent: Option<usize>,
    /// Seconds on the app's clock. Older than now means already grown.
    pub born: f32,
    pub ended: Option<f32>,
    pub state: Growth,
}

/// One tool call.
#[derive(Clone, Debug, PartialEq)]
pub struct LeafInput {
    pub key: String,
    pub limb: usize,
    pub role: Role,
    pub born: f32,
    pub failed: bool,
    /// Still running.
    pub live: bool,
}
