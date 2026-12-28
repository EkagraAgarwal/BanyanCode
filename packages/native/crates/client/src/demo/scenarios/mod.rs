//! Demo sessions to choose from. Each one is a file of its own that builds a seed and a script
//! with the helpers in [`super`].

use super::{Beat, Seed};
use crate::model::{Id, Millis};

mod bug_hunt;
mod kit;
mod migration;
mod race;
mod recovery;
mod steer;

pub struct Scenario {
    pub id: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub seed: fn(Millis) -> Seed,
    pub script: fn(Millis) -> Vec<Beat>,
    pub reply: fn(&Id, &str, Millis) -> Vec<Beat>,
}

const PASSKEY: Option<Scenario> = Some(Scenario {
    id: "passkey",
    title: "Add passkey sign-in",
    about: "A lead plans the work, two coders build it, a reviewer checks it. It asks you one question and one permission.",
    seed: super::seed,
    script: super::script,
    reply: super::reply,
});

const SLOTS: &[Option<Scenario>] =
    &[PASSKEY, bug_hunt::SCENARIO, race::SCENARIO, recovery::SCENARIO, migration::SCENARIO, steer::SCENARIO];

pub fn all() -> impl Iterator<Item = &'static Scenario> {
    SLOTS.iter().flatten()
}

pub fn find(id: &str) -> Option<&'static Scenario> {
    all().find(|scenario| scenario.id == id)
}
