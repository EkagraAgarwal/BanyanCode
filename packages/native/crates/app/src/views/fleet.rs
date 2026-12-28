use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Window, div};

use crate::state::AppState;

pub struct Fleet {
    _state: Entity<AppState>,
}

impl Fleet {
    pub fn new(state: Entity<AppState>, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self { _state: state }
    }
}

impl Render for Fleet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The fleet view is not built yet; the pane stays empty rather than showing placeholder words.
        div().size_full()
    }
}
