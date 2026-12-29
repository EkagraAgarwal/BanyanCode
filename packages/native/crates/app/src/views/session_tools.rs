//! Session and service tools offered by the command palette: undo, redo, copy,
//! transfer, pairing, reload and restart, with their dialogs.

use std::path::PathBuf;

use banyan_client::session_tools::{last_reply, pairing_links, redo_target, transcript_markdown, undo_target};
use banyan_client::{Id, discovery};
use gpui_kit::component::button::{Button, ButtonVariant};
use gpui_kit::component::dialog::{Dialog, DialogButtonProps};
use gpui_kit::component::{Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, Context, Entity, FontWeight, PathPromptOptions, SharedString, Window, div, px};
use serde_json::Value;

use crate::state::{AppState, Signal};
use crate::theme::Palette;
use crate::views::settings::{self, Page};
use crate::views::{btw, debug_info, stats, worktrees};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Undo,
    Redo,
    Compact,
    CopyReply,
    CopyTranscript,
    CopySessionId,
    Export,
    Import,
    Fork,
    Reload,
    Restart,
    Pair,
    Stats,
    Swarm,
    SideQuestion,
    Worktrees,
    DebugInfo,
}

pub struct Choice {
    pub label: &'static str,
    pub detail: &'static str,
    pub tool: Tool,
}

/// The tools that can work right now, in the order the palette shows them.
pub fn choices(state: &AppState) -> Vec<Choice> {
    let shown = state.shown();
    let transcript = shown.and_then(|id| state.store.transcript(id));
    let revert = shown
        .and_then(|id| state.store.session(id))
        .and_then(|session| session.info.revert.as_ref().map(|revert| revert.message.clone()));
    let messages = transcript.map(|transcript| transcript.messages.as_slice()).unwrap_or_default();
    let connected = state.api.is_some() || state.demo.is_some();
    let mut all = Vec::new();
    let mut push = |label, detail, tool| all.push(Choice { label, detail, tool });
    if undo_target(messages, revert.as_deref()).is_some() {
        push("Undo last message", "Session", Tool::Undo);
    }
    if redo_target(messages, revert.as_deref()).is_some() {
        push("Redo last message", "Session", Tool::Redo);
    }
    if shown.is_some() {
        push("Compact the conversation", "Session", Tool::Compact);
    }
    if last_reply(messages).is_some() {
        push("Copy the last reply", "Session", Tool::CopyReply);
    }
    if transcript.is_some_and(|transcript| !transcript.messages.is_empty()) {
        push("Copy transcript as Markdown", "Session", Tool::CopyTranscript);
    }
    if shown.is_some() {
        push("Copy session ID", "Session", Tool::CopySessionId);
        push("Export session to a file", "Session", Tool::Export);
        push("Fork session", "Session", Tool::Fork);
    }
    if connected {
        push("Import a session from a file", "Service", Tool::Import);
        push("Reload configuration", "Service", Tool::Reload);
    }
    if connected && !discovery::uses_named_server() {
        push("Restart the service", "Service", Tool::Restart);
    }
    if connected {
        push("Pair a device", "Service", Tool::Pair);
    }
    if shown.is_some() {
        push("Ask a side question", "Session", Tool::SideQuestion);
    }
    if state.api.is_some() {
        push("Worktrees", "Project", Tool::Worktrees);
    }
    push("Usage stats", "Service", Tool::Stats);
    push("Swarm mode", "Engine settings", Tool::Swarm);
    push("Debug info", "App", Tool::DebugInfo);
    all
}

pub fn run(state: &Entity<AppState>, tool: Tool, window: &mut Window, cx: &mut App) {
    match tool {
        Tool::Undo => state.update(cx, |state, cx| state.undo_last_message(cx)),
        Tool::Redo => state.update(cx, |state, cx| state.redo_message(cx)),
        Tool::Compact => state.update(cx, |state, cx| state.compact_session(cx)),
        Tool::Fork => state.update(cx, |state, cx| state.fork_shown(cx)),
        Tool::Reload => state.update(cx, |state, cx| state.reload_configuration(cx)),
        Tool::Restart => confirm_restart(state.clone(), window, cx),
        Tool::Stats => stats::open(state, window, cx),
        Tool::Swarm => settings::open_page(state.clone(), Page::Engine, window, cx),
        Tool::SideQuestion => {
            btw::open(state, None, window, cx);
        }
        Tool::Worktrees => worktrees::open(state, window, cx),
        Tool::DebugInfo => debug_info::open(state, window, cx),
        Tool::Pair => open_pair(state.clone(), window, cx),
        Tool::Export => confirm_export(state.clone(), window, cx),
        Tool::Import => start_import(state.clone(), cx),
        Tool::CopyReply => copy_reply(state, cx),
        Tool::CopyTranscript => copy_transcript(state, cx),
        Tool::CopySessionId => copy_session_id(state, cx),
    }
}

fn say(state: &Entity<AppState>, text: impl Into<SharedString>, cx: &mut App) {
    state.update(cx, |state, cx| state.notice(text, cx));
}

fn done(state: &Entity<AppState>, text: impl Into<SharedString>, cx: &mut App) {
    state.update(cx, |state, cx| state.done(text, cx));
}

fn copy_reply(state: &Entity<AppState>, cx: &mut App) {
    if state.read(cx).demo.is_some() {
        return say(state, "Copying is not available in the demo.", cx);
    }
    let Some(id) = state.read(cx).shown().cloned() else {
        return say(state, "Open a session first.", cx);
    };
    let Some(text) = state.read(cx).store.transcript(&id).and_then(|transcript| last_reply(&transcript.messages))
    else {
        return say(state, "There is no reply to copy yet.", cx);
    };
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    done(state, "Copied the last reply.", cx);
}

fn copy_transcript(state: &Entity<AppState>, cx: &mut App) {
    if state.read(cx).demo.is_some() {
        return say(state, "Copying is not available in the demo.", cx);
    }
    let Some(id) = state.read(cx).shown().cloned() else {
        return say(state, "Open a session first.", cx);
    };
    let markdown = {
        let app = state.read(cx);
        app.store.session(&id).map(|session| {
            let messages =
                app.store.transcript(&id).map(|transcript| transcript.messages.as_slice()).unwrap_or_default();
            transcript_markdown(&session.info, messages)
        })
    };
    let Some(markdown) = markdown else {
        return say(state, "Open a session first.", cx);
    };
    cx.write_to_clipboard(ClipboardItem::new_string(markdown));
    done(state, "Copied the transcript as Markdown.", cx);
}

fn copy_session_id(state: &Entity<AppState>, cx: &mut App) {
    if state.read(cx).demo.is_some() {
        return say(state, "Copying is not available in the demo.", cx);
    }
    let Some(id) = state.read(cx).shown().cloned() else {
        return say(state, "Open a session first.", cx);
    };
    cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()));
    done(state, "Copied the session ID.", cx);
}

fn confirm_export(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(id) = state.read(cx).shown().cloned() else {
        return say(&state, "Open a session first.", cx);
    };
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let state = state.clone();
        let id = id.clone();
        dialog
            .title("Export session")
            .shadow(Vec::new())
            .description(
                "The file contains the whole conversation, including every message in this session. It may include code and other private details. Keep it somewhere only you can open.",
            )
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Choose file...")
                    .cancel_text("Cancel")
                    .show_cancel(true),
            )
            .on_ok(move |_, _, cx| {
                start_export(state.clone(), id.clone(), cx);
                true
            })
    });
}

fn start_export(state: Entity<AppState>, id: Id, cx: &mut App) {
    if state.read(cx).demo.is_some() {
        return say(&state, "Exporting a session is not available in the demo.", cx);
    }
    let Some(api) = state.read(cx).api.clone() else {
        return say(&state, "Could not export the session: the service is not connected.", cx);
    };
    let folder = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
    let suggested = format!("{id}.json");
    let picked = cx.prompt_for_new_path(&folder, Some(&suggested));
    cx.spawn(async move |cx| {
        let path = match picked.await {
            Ok(Ok(Some(path))) => path,
            Ok(Ok(None)) => return,
            Ok(Err(error)) => {
                cx.update(|cx| say(&state, format!("The save window did not open: {error}"), cx));
                return;
            }
            Err(_) => return,
        };
        let shown = path.display().to_string();
        let transfer = match api.export_session(&id).await {
            Ok(transfer) => transfer,
            Err(error) => {
                cx.update(|cx| say(&state, format!("Could not export the session: {error}"), cx));
                return;
            }
        };
        let text = match serde_json::to_string_pretty(&transfer) {
            Ok(text) => text,
            Err(error) => {
                cx.update(|cx| say(&state, format!("Could not prepare the export file: {error}"), cx));
                return;
            }
        };
        let written = cx.background_executor().spawn(async move { std::fs::write(&path, text) }).await;
        cx.update(|cx| match written {
            Ok(()) => done(&state, format!("Exported the session to {shown}."), cx),
            Err(error) => say(&state, format!("Could not write {shown}: {error}"), cx),
        });
    })
    .detach();
}

fn start_import(state: Entity<AppState>, cx: &mut App) {
    if state.read(cx).demo.is_some() {
        return say(&state, "Importing a session is not available in the demo.", cx);
    }
    let Some(api) = state.read(cx).api.clone() else {
        return say(&state, "Could not import a session: the service is not connected.", cx);
    };
    let directory = state.read(cx).directory.clone();
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Import".into()),
    });
    cx.spawn(async move |cx| {
        let path = match picked.await {
            Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                Some(path) => path,
                None => return,
            },
            Ok(Ok(None)) => return,
            Ok(Err(error)) => {
                cx.update(|cx| say(&state, format!("The file window did not open: {error}"), cx));
                return;
            }
            Err(_) => return,
        };
        let shown = path.display().to_string();
        let read = cx.background_executor().spawn(async move { std::fs::read_to_string(&path) }).await;
        let text = match read {
            Ok(text) => text,
            Err(error) => {
                cx.update(|cx| say(&state, format!("Could not read {shown}: {error}"), cx));
                return;
            }
        };
        let transfer: Value = match serde_json::from_str(&text) {
            Ok(transfer) => transfer,
            Err(_) => {
                cx.update(|cx| say(&state, format!("Could not import {shown}: the file is not valid JSON."), cx));
                return;
            }
        };
        match api.import_session(&transfer, &directory).await {
            Ok(info) => {
                let id = info.id.clone();
                cx.update(|cx| {
                    state.update(cx, |state, cx| {
                        state.store.put_session(info);
                        cx.emit(Signal::Store(banyan_client::Change::Sessions));
                        state.open(id, cx);
                        state.done("Imported the session.", cx);
                    });
                });
            }
            Err(error) => {
                cx.update(|cx| say(&state, format!("Could not import the session: {error}"), cx));
            }
        }
    })
    .detach();
}

fn confirm_restart(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let state = state.clone();
        dialog
            .title("Restart the service?")
            .shadow(Vec::new())
            .description(
                "Restarting stops every agent that is running, including work in other windows, and starts the BanyanCode service again. The app connects again on its own.",
            )
            .button_props(
                DialogButtonProps::default()
                    .ok_text("Restart the service")
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text("Cancel")
                    .show_cancel(true),
            )
            .on_ok(move |_, _, cx| {
                state.update(cx, |state, cx| state.restart_service(cx));
                true
            })
    });
}

enum PairState {
    Idle,
    Waiting,
    Ready { code: String, links: Vec<String>, expires: u64 },
    Message(SharedString),
}

struct PairDialog {
    state: Entity<AppState>,
    status: PairState,
}

impl PairDialog {
    fn create(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).demo.is_some() {
            self.status = PairState::Message("Pairing is not available in the demo.".into());
            cx.notify();
            return;
        }
        let Some(api) = self.state.read(cx).api.clone() else {
            self.status = PairState::Message("The service is not connected.".into());
            cx.notify();
            return;
        };
        self.status = PairState::Waiting;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let info = api.info().await;
            let code = api.pair().await;
            this.update(cx, |this, cx| {
                this.status = match (info, code) {
                    (Ok(info), Ok(code)) => PairState::Ready {
                        links: pairing_links(&info, &code.code),
                        code: code.code,
                        expires: code.expires_in,
                    },
                    (Err(error), _) | (_, Err(error)) => {
                        PairState::Message(format!("Could not create a pairing code: {error}").into())
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for PairDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let waiting = matches!(self.status, PairState::Waiting);
        let mut column = v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Create a code, then open one of the links on the other device. A code works once."),
            )
            .child(
                h_flex().child(
                    Button::new("pair-create")
                        .small()
                        .label(if matches!(self.status, PairState::Idle) {
                            "Create pairing link"
                        } else {
                            "Create a new link"
                        })
                        .disabled(waiting)
                        .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                ),
            );
        match &self.status {
            PairState::Idle => {}
            PairState::Waiting => {
                column = column.child(div().text_sm().text_color(p.muted).child("Creating a code..."));
            }
            PairState::Message(message) => {
                column = column.child(div().text_sm().text_color(p.coral).child(message.clone()));
            }
            PairState::Ready { code, links, expires } => {
                column = column.child(div().text_xs().text_color(p.faint).child("Code")).child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(p.corners.normal)
                        .bg(p.lifted)
                        .text_lg()
                        .font_weight(FontWeight::MEDIUM)
                        .child(code.clone()),
                );
                if links.is_empty() {
                    column = column.child(div().text_sm().text_color(p.muted).child(
                        "The service did not report a connection address. Use the code on your service address.",
                    ));
                } else {
                    column = column.child(div().text_xs().text_color(p.faint).child("Links"));
                    for link in links {
                        let copied = link.clone();
                        column = column.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(div().flex_1().min_w_0().truncate().text_sm().child(link.clone()))
                                .child(
                                    Button::new(SharedString::from(format!("pair-copy-{link}")))
                                        .small()
                                        .label("Copy")
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                                        }),
                                ),
                        );
                    }
                }
                let expiry = if *expires >= 60 {
                    format!("The code expires in {} minutes.", expires / 60)
                } else {
                    format!("The code expires in {expires} seconds.")
                };
                column = column.child(div().text_sm().text_color(p.muted).child(expiry));
            }
        }
        column
    }
}

fn open_pair(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| PairDialog { state, status: PairState::Idle });
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let width = (window.viewport_size().width - px(48.)).min(px(560.));
        dialog
            .title("Pair a device")
            .shadow(Vec::new())
            .close_button(true)
            .on_ok(|_, _, _| false)
            .w(width)
            .child(view.clone())
    });
}
