use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Window, div};

use crate::state::AppState;
use crate::theme::Palette;

pub struct Sessions {
    _state: Entity<AppState>,
}

impl Sessions {
    pub fn new(state: Entity<AppState>, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self { _state: state }
    }
}

impl Render for Sessions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_4().text_color(Palette::of(cx).faint).child("Sessions")
    }
}
