use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Window, div};

use crate::state::AppState;
use crate::theme::Palette;

pub struct Grove {
    _state: Entity<AppState>,
}

impl Grove {
    pub fn new(state: Entity<AppState>, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self { _state: state }
    }
}

impl Render for Grove {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_4().text_color(Palette::of(cx).faint).child("Grove")
    }
}
