//! The reading tools this build has. Adding one is a `mod` line and a list entry, so tools can be
//! taken one at a time. `.gitattributes` lets git keep both sides when two tools add theirs.
#![allow(dead_code, reason = "a build may carry any set of tools")]

pub mod compare;
pub mod history;

pub mod places;
pub mod conflicts;
pub mod test_map;
pub mod split;
pub mod reader;
pub mod copies;
pub mod summary;

use gpui_kit::{AnyView, App, Entity, Window};

use super::Desk;

pub struct Tool {
    /// Its key in the settings file.
    pub id: &'static str,
    pub name: &'static str,
    /// What it does, in one sentence for the settings.
    pub line: &'static str,
    pub open: fn(Entity<Desk>, &mut Window, &mut App) -> AnyView,
}

#[rustfmt::skip]
pub const TOOLS: &[&Tool] = &[
    &compare::TOOL,
    &history::TOOL,
    &places::TOOL,
    &conflicts::TOOL,
    &test_map::TOOL,
    &split::TOOL,
    &reader::TOOL,
    &copies::TOOL,
    &summary::TOOL,
];
