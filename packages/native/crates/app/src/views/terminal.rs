use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Window, div};

use crate::state::AppState;

pub struct Terminal {
    _state: Entity<AppState>,
}

impl Terminal {
    pub fn new(state: Entity<AppState>, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self { _state: state }
    }
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The terminal is not built yet; the pane stays empty rather than showing placeholder words.
        div().size_full()
    }
}
