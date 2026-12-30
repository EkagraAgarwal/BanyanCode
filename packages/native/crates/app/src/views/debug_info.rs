//! Versions and connection details for a bug report, without secrets.

use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, Entity, Window, div, px};

use crate::state::{AppState, Connection};
use crate::theme::Palette;

pub fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let app_version = env!("CARGO_PKG_VERSION").to_owned();
    let state = state.read(cx);
    let service_version =
        state.api.as_ref().and_then(|api| api.endpoint().version.clone()).unwrap_or_else(|| "Unknown".into());
    let os = format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH);
    let session = state.shown().map(|id| id.to_string()).unwrap_or_else(|| "None".into());
    let model = state.model_in_use().map(|model| model.label()).unwrap_or_else(|| "Default".into());
    let connection = match &state.connection {
        Connection::Starting(_) => "Connecting",
        Connection::Live => "Connected",
        Connection::Lost(_) => "Disconnected",
        Connection::Failed(_) => "Connection failed",
        Connection::Demo => "Demo, no service",
    };
    let rows = [
        ("App version", app_version.clone()),
        ("Service version", service_version.clone()),
        ("OS", os.clone()),
        ("Session ID", session.clone()),
        ("Model", model.clone()),
        ("Connection", connection.to_owned()),
    ];
    let summary = summary(&rows);
    let update = update_command(&app_version);
    let window_width = window.viewport_size().width;
    window.open_dialog(cx, move |dialog: Dialog, _, cx| {
        let p = Palette::of(cx);
        dialog
            .title("Debug info")
            .shadow(Vec::new())
            .close_button(true)
            .on_ok(|_, _, _| false)
            .w((window_width - px(48.)).min(px(560.)))
            .child(
                v_flex()
                    .gap_3()
                    .children(rows.iter().map(|(label, value)| {
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(div().w(px(120.)).flex_none().text_sm().text_color(p.muted).child(*label))
                            .child(div().flex_1().min_w_0().text_sm().child(value.clone()))
                    }))
                    .child({
                        let copy = summary.clone();
                        h_flex().child(
                            Button::new("debug-copy")
                                .small()
                                .icon(gpui_kit::component::IconName::Copy)
                                .label("Copy")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                }),
                        )
                    })
                    .child(div().h(px(1.)).w_full().bg(p.line))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(format!("To update: {update}")))
                            .child({
                                let copy = update.clone();
                                Button::new("debug-copy-update").small().label("Copy").on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                })
                            }),
                    ),
            )
    });
}

fn summary(rows: &[(&str, String)]) -> String {
    rows.iter().map(|(label, value)| format!("{label}: {value}")).collect::<Vec<_>>().join("\n")
}

fn update_command(version: &str) -> String {
    let tag = if version.contains("-dev.") { "dev" } else { "latest" };
    format!("npm install -g banyancode@{tag}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_tag_follows_the_version() {
        assert_eq!(update_command("26.12.9"), "npm install -g banyancode@latest");
        assert_eq!(update_command("26.12.9-dev.a976ec0"), "npm install -g banyancode@dev");
        assert_eq!(update_command("0.1.0-dev"), "npm install -g banyancode@latest");
    }

    #[test]
    fn summary_lists_only_safe_fields() {
        let text = summary(&[("App version", "1".into()), ("Connection", "Connected".into())]);
        assert_eq!(text, "App version: 1\nConnection: Connected");
    }
}
