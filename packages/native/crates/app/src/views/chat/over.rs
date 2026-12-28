//! A place near the bottom of the transcript, above "Jump to latest", for a small note another view draws there.

use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Global, div, px};

#[derive(Default)]
struct Over(Option<AnyView>);

impl Global for Over {}

/// The chat has to be told to draw again after this.
pub fn put(view: Option<AnyView>, cx: &mut App) {
    cx.default_global::<Over>().0 = view;
}

pub(super) fn shown(cx: &App) -> Option<impl IntoElement + use<>> {
    let view = cx.try_global::<Over>()?.0.clone()?;
    let spot = div().absolute().bottom(px(52.)).left_0().right_0().px_4().flex().justify_center();
    Some(div().relative().flex_none().w_full().h_0().child(spot.child(view)))
}
