//! Optional pieces for a newcomer's first minutes and for showing the app to others.
//!
//! Each piece is one file with a [`Piece`] in it, off until its switch in settings is on.
//! A piece never changes another view: it opens dialogs, or draws beside the app in [`host::Host`].

pub mod host;

mod doctor;
mod export;
mod firsts;
mod guide;
mod help;
mod hints;
mod legend;
mod news;
mod player;
mod practice;
mod present;
mod recorder;
mod sample;
mod tour;

use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Entity, FontWeight, KeyBinding, Role, Window, actions, div, px};

use crate::settings::Settings;
use crate::state::{AppState, Source};
use crate::theme::Palette;

actions!(banyan_start, [OpenStart]);

/// One line in the start menu.
pub struct Command {
    pub label: &'static str,
    pub about: &'static str,
    pub run: fn(&Entity<AppState>, &mut Window, &mut App),
}

type Draw = fn(&Entity<AppState>, &mut Window, &mut App) -> Option<AnyElement>;

/// An optional piece and the places it can appear.
pub struct Piece {
    /// Its key in the settings file.
    pub id: &'static str,
    pub label: &'static str,
    pub about: &'static str,
    pub commands: &'static [Command],
    /// Key bindings of its own, installed at launch. Check [`on`] before acting on them.
    pub keys: Option<fn(&mut App)>,
    /// Runs each time the app opens on a session source, and when the switch is turned on.
    pub begin: Option<fn(&Entity<AppState>, &mut Window, &mut App)>,
    /// A bar under the app.
    pub bar: Option<Draw>,
    /// Drawn over the app. Position it absolutely.
    pub overlay: Option<Draw>,
}

impl Piece {
    #[allow(dead_code)]
    pub const fn new(id: &'static str, label: &'static str, about: &'static str) -> Self {
        Self { id, label, about, commands: &[], keys: None, begin: None, bar: None, overlay: None }
    }
}

const SLOTS: &[Option<Piece>] = &[
    guide::PIECE,
    doctor::PIECE,
    sample::PIECE,
    help::PIECE,
    hints::PIECE,
    firsts::PIECE,
    legend::PIECE,
    player::PIECE,
    practice::PIECE,
    tour::PIECE,
    recorder::PIECE,
    present::PIECE,
    export::PIECE,
    news::PIECE,
];

pub fn pieces() -> impl Iterator<Item = &'static Piece> {
    SLOTS.iter().flatten()
}

pub fn on(id: &str, cx: &App) -> bool {
    Settings::get(cx).start.contains(id)
}

fn active(cx: &App) -> Vec<&'static Piece> {
    pieces().filter(|piece| on(piece.id, cx)).collect()
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("f1", OpenStart, None)]);
    for keys in pieces().filter_map(|piece| piece.keys) {
        keys(cx);
    }
}

/// What the command line asks for: `--demo`, `--demo=<scenario>`, or a project folder.
pub fn source(arguments: &[String], directory: Option<String>) -> Source {
    let scenario = arguments.iter().find_map(|argument| argument.strip_prefix("--demo="));
    match scenario {
        Some(id) => Source::Scenario { id: id.to_owned(), hold: false },
        None if arguments.iter().any(|argument| argument == "--demo") => Source::Demo,
        None => Source::Service { directory },
    }
}

/// The switches, for the settings window.
pub fn switches(p: Palette, cx: &App) -> Div {
    let rows = pieces().map(|piece| {
        h_flex()
            .gap_3()
            .py_1()
            .child(Switch::new(piece.id).checked(on(piece.id, cx)).accessibility_label(piece.label).on_click(
                move |&on, window, cx| {
                    Settings::change(cx, |settings| {
                        if on {
                            settings.start.insert(piece.id.to_owned());
                        } else {
                            settings.start.remove(piece.id);
                        }
                    });
                    if on {
                        host::begin(piece, window, cx);
                    }
                },
            ))
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_sm().child(piece.label))
                    .child(div().text_sm().text_color(p.muted).child(piece.about)),
            )
    });
    v_flex()
        .gap_2()
        .child(div().pt_2().text_sm().font_weight(FontWeight::MEDIUM).child("Getting started and demos"))
        .child(div().text_sm().text_color(p.muted).child("F1 opens the start menu with every piece that is on."))
        .children(rows)
}

/// The start menu: every command of every piece that is on.
pub fn open(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    window.open_dialog(cx, move |dialog: Dialog, window, cx| {
        let p = Palette::of(cx);
        let pieces = active(cx);
        let commands: Vec<_> = pieces.iter().flat_map(|piece| piece.commands).collect();
        let rows = commands.iter().enumerate().map(|(ix, command)| {
            let (state, run) = (state.clone(), command.run);
            v_flex()
                .id(("start-command", ix))
                .role(Role::Button)
                .aria_label(command.label)
                .tab_index(0)
                .px_3()
                .py_2()
                .rounded(px(7.))
                .cursor_pointer()
                .hover(|row| row.bg(p.lifted))
                .focus_visible(|row| row.bg(p.lifted))
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(command.label))
                .child(div().text_sm().text_color(p.muted).child(command.about))
                .on_click(move |_, window, cx| {
                    window.close_all_dialogs(cx);
                    run(&state, window, cx);
                })
        });
        let height = (window.viewport_size().height - px(180.)).min(px(620.));
        dialog
            .title(h_flex().gap_2().child("Start here").children(Kbd::global_binding_for_action(&OpenStart, window)))
            .w((window.viewport_size().width - px(48.)).min(px(520.)))
            .margin_top(px(60.))
            .child(if commands.is_empty() {
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Nothing is on yet. Turn pieces on in Settings, Behaviour, under Getting started and demos.")
                    .into_any_element()
            } else {
                v_flex().id("start-menu").max_h(height).overflow_y_scroll().gap_1().children(rows).into_any_element()
            })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piece_ids_are_unique() {
        let mut ids: Vec<_> = pieces().map(|piece| piece.id).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count);
    }

    #[test]
    fn the_command_line_picks_a_source() {
        let arguments = |list: &[&str]| list.iter().map(|text| text.to_string()).collect::<Vec<_>>();
        assert!(matches!(source(&arguments(&["--demo"]), None), Source::Demo));
        assert!(
            matches!(source(&arguments(&["--demo=race"]), None), Source::Scenario { id, hold: false } if id == "race")
        );
        let folder = source(&arguments(&["work"]), Some("work".into()));
        assert!(matches!(folder, Source::Service { directory: Some(directory) } if directory == "work"));
    }
}
