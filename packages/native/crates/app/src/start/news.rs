//! What's new: `NEWS.md` in a window, which opens by itself once after an update.

mod notes;
#[cfg(test)]
mod shortcuts;

use std::sync::OnceLock;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Entity, FontWeight, Window, div, px};

use self::notes::{Line, Next, Release};
use super::{Command, Piece};
use crate::settings::Settings;
use crate::state::{AppState, Stage};
use crate::theme::Palette;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Other pieces open their dialogs first; this one can wait for the next launch.
const SETTLE: Duration = Duration::from_millis(900);

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command { label: "What's new", about: "What changed in each version.", run: open }],
    begin: Some(begin),
    ..Piece::new("news", "What's new", "Opens once after an update and shows what changed.")
});

fn releases() -> &'static [Release] {
    static RELEASES: OnceLock<Vec<Release>> = OnceLock::new();
    RELEASES.get_or_init(|| notes::parse(include_str!("../../../../NEWS.md")))
}

fn next(cx: &App) -> Next {
    notes::next(&Settings::get(cx).start_seen, VERSION, releases())
}

fn begin(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    match next(cx) {
        Next::Nothing => {}
        Next::Remember => remember(cx),
        Next::Show => {
            let state = state.clone();
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(SETTLE).await;
                    cx.update(|window, cx| {
                        // Not remembered when another dialog is up, so it gets its turn next time.
                        if window.has_active_dialog(cx) || !super::on("news", cx) || next(cx) != Next::Show {
                            return;
                        }
                        remember(cx);
                        open(&state, window, cx);
                    })
                    .ok();
                })
                .detach();
        }
    }
}

fn remember(cx: &mut App) {
    Settings::change(cx, |settings| notes::remember(&mut settings.start_seen, VERSION));
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    let state = state.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, cx| {
        let p = Palette::of(cx);
        let size = window.viewport_size();
        let shown = releases().iter().enumerate().map(|(ix, release)| section(ix, release, &state, p));
        dialog
            .title("What's new")
            .w((size.width - px(48.)).min(px(600.)))
            .margin_top((size.height * 0.1).min(px(80.)))
            .child(if releases().is_empty() {
                div().text_sm().text_color(p.muted).child("There are no notes for this version.").into_any_element()
            } else {
                v_flex()
                    .id("news")
                    .max_h((size.height * 0.9 - px(110.)).min(px(620.)))
                    .overflow_y_scroll()
                    .gap_6()
                    .pr_3()
                    .children(shown)
                    .into_any_element()
            })
    });
}

fn section(ix: usize, release: &Release, state: &Entity<AppState>, p: Palette) -> Div {
    let title = h_flex()
        .flex_wrap()
        .gap_2()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Version {}", release.version)))
        .when(release.preview, |title| title.child(tag("Preview", p)))
        .when(release.version == VERSION, |title| title.child(tag("This version", p)))
        .child(div().flex_1())
        .children(release.date.as_ref().map(|date| div().text_sm().text_color(p.muted).child(notes::day(date))));
    let groups = release.groups.iter().enumerate().map(|(group_ix, group)| {
        let rows =
            group.lines.iter().enumerate().map(|(at, line)| row(format!("{ix}-{group_ix}-{at}"), line, state, p));
        v_flex()
            .gap_2()
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(p.muted).child(group.kind.title()))
            .children(rows)
    });
    v_flex().gap_3().child(title).children(groups)
}

fn row(id: String, line: &Line, state: &Entity<AppState>, p: Palette) -> Div {
    let show = line.stage.map(|stage| {
        let state = state.clone();
        let name = Stage::ALL.iter().find(|(known, _)| *known == stage).map_or("", |(_, name)| name);
        Button::new(gpui_kit::SharedString::from(format!("news-show-{id}")))
            .outline()
            .xsmall()
            .label("Show me")
            .accessibility_label(format!("Show me {name}"))
            .on_click(move |_, window, cx| {
                window.close_all_dialogs(cx);
                state.update(cx, |state, cx| state.show(stage, cx));
            })
    });
    h_flex()
        .items_start()
        .gap_3()
        .child(div().mt(px(7.)).size(px(5.)).flex_none().rounded(px(1.)).bg(p.line_strong))
        .child(div().flex_1().min_w_0().text_sm().child(line.text.clone()))
        .children(show)
}

fn tag(text: &'static str, p: Palette) -> Div {
    div().px_2().rounded(px(6.)).border_1().border_color(p.line_strong).text_xs().text_color(p.muted).child(text)
}
