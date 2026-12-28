//! Room between the chat's header and the transcript, for a bar another view draws there.

use gpui_kit::{AnyView, App, Global};

#[derive(Default)]
struct Above(Option<AnyView>);

impl Global for Above {}

/// The chat has to be told to draw again after this.
pub fn put(view: Option<AnyView>, cx: &mut App) {
    cx.default_global::<Above>().0 = view;
}

pub(super) fn shown(cx: &App) -> Option<AnyView> {
    cx.try_global::<Above>()?.0.clone()
}
