use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};

use crate::state::AppState;

pub fn open(_state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog: Dialog, _, _| dialog.title("Settings").child("Settings"));
}
