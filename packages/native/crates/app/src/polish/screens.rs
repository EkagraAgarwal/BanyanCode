//! What shows while there is nothing to show yet.

mod clearing;
mod failed;
mod loading;
pub mod offline;
pub mod service;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Window, div};

use super::Switch;
use crate::state::AppState;

pub const SWITCHES: &[Switch] = &[service::SWITCH, loading::SWITCH, failed::SWITCH, offline::SWITCH, clearing::SWITCH];

pub fn over_sessions(state: &Entity<AppState>, list: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
    let over = loading::sessions(state, window, cx).or_else(|| failed::sessions(state, cx));
    laid(list, over)
}

pub fn over_chat(state: &Entity<AppState>, chat: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
    let over = loading::chat(state, window, cx).or_else(|| failed::chat(state, cx));
    laid(chat, over)
}

pub fn over_grove(state: &Entity<AppState>, grove: AnyElement, cx: &App) -> AnyElement {
    laid(grove, clearing::card(state, cx))
}

fn laid(panel: AnyElement, over: Option<AnyElement>) -> AnyElement {
    match over {
        Some(over) => div().relative().size_full().child(panel).child(over).into_any_element(),
        None => panel,
    }
}
