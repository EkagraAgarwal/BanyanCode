//! Every view, and the one habit they share: pointing at an agent in one shows it in all.

use banyan_client::Id;
use gpui_kit::{App, Entity, Window};

use crate::state::AppState;

pub mod again;
pub mod btw;
pub mod chat;
pub mod code;
pub mod context_panel;
pub mod debug_info;
pub mod find;
pub mod fleet;
pub mod follow;
pub mod forest;
pub mod glance;
pub mod goal;
pub mod grove;
pub mod insight;
pub mod lapse;
pub mod lapse_page;
pub mod look;
pub mod map;
pub mod model_list;
pub mod moment;
pub mod palette;
pub mod plan;
pub mod progress;
pub mod review;
pub mod roll;
pub mod session_tools;
pub mod sessions;
pub mod settings;
pub mod settings_agents;
pub mod settings_connections;
pub mod settings_engine;
pub mod spend_panel;
pub mod stats;
pub mod terminal;
pub mod timeline;
pub mod update;
pub mod worktrees;

/// For `on_hover` of anything that stands for one agent.
pub fn pointing(state: &Entity<AppState>, id: Id) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let state = state.clone();
    move |over, _, cx| {
        state.update(cx, |state, cx| match over {
            true => state.point_at(Some(id.clone()), cx),
            false => state.point_away(&id, cx),
        });
    }
}
