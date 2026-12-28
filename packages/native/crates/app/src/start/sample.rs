//! Make a sample project: a tiny folder with a planted bug, opened with a first message ready to send.

use std::path::PathBuf;

use banyan_client::checkup::{self, Tool};
use banyan_client::sample::{self, History, Made};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, PathPromptOptions, SharedString, Task, Window, div, px};

use super::{Command, Piece, guide, host};
use crate::state::{AppState, Connection, Source};
use crate::theme::Palette;
use crate::views::sessions::choose_project;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Make a sample project",
        about: "Writes a tiny project with a planted bug and a failing test, so you can try an agent without risk.",
        run: open,
    }],
    ..Piece::new("sample", "Sample project", "Makes a tiny project with one planted bug to try a first task on.")
});

struct Sample {
    state: Entity<AppState>,
    /// The folder the project goes into.
    parent: Option<PathBuf>,
    home: Option<String>,
    node: Option<Tool>,
    trouble: Option<SharedString>,
    making: Option<Task<()>>,
}

fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Sample::new(state.clone(), cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        dialog
            .title("Make a sample project")
            .w((size.width - px(48.)).min(px(560.)))
            .margin_top((size.height * 0.14).min(px(130.)))
            .child(view.clone())
    });
}

impl Sample {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let node = checkup::tool(sample::RUNTIME);
        cx.spawn(async move |this, cx| {
            let node = node.await;
            this.update(cx, |this, cx| {
                this.node = Some(node);
                cx.notify();
            })
            .ok();
        })
        .detach();
        let home = checkup::home();
        Self { state, parent: home.clone().map(PathBuf::from), home, node: None, trouble: None, making: None }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let answer = picked.await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(Ok(Some(paths))) => {
                        this.parent = paths.into_iter().next().or(this.parent.take());
                        this.trouble = None;
                    }
                    Ok(Err(error)) => this.trouble = Some(format!("The folder window did not open: {error}").into()),
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.parent.clone() else { return };
        self.trouble = None;
        let made = sample::make(parent);
        self.making = Some(cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            this.update_in(cx, |this, window, cx| {
                this.making = None;
                match made {
                    Ok(made) => this.start(made, window, cx),
                    Err(reason) => this.trouble = Some(reason.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn start(&self, made: Made, window: &mut Window, cx: &mut Context<Self>) {
        let directory = made.directory.display().to_string();
        let place = checkup::tidy(&directory, self.home.as_deref());
        choose_project(&self.state, directory, cx);
        let live = self.state.read(cx).connection == Connection::Live;
        window.push_notification(told(&made.history, &place, live), cx);
        guide::suggest(&self.state, sample::PROMPT, window, cx);
    }
}

fn told(history: &History, place: &str, live: bool) -> Notification {
    let next = if live {
        "A first message is in the chat. Read it, then press enter to send it."
    } else {
        "A first message is in the chat. You can send it once the service is connected."
    };
    match history {
        History::Committed => Notification::success(format!("The sample project is in {place}. {next}")),
        History::NoGit => Notification::warning(format!(
            "The sample project is in {place}, without git, because git was not found. Review and undo need it. {next}"
        )),
        History::Failed(reason) => Notification::warning(format!(
            "The sample project is in {place}, but git made no first commit: {reason} {next}"
        )),
    }
}

impl Render for Sample {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let line = |text: &'static str| div().child(text);
        let view = v_flex()
            .gap_3()
            .text_sm()
            .text_color(p.muted)
            .child(line("A tiny shop in JavaScript, four small files. An order of three or more items should get 10% off, but an order of exactly three does not."))
            .child(line("One test fails because of it. Finding and fixing it is a good first task for an agent, and none of your own code is involved."));
        if self.state.read(cx).demo.is_some() {
            return view
                .child(div().text_color(p.text).child("A real agent has to work on it, so this needs the BanyanCode service. The demo only plays a script."))
                .child(h_flex().child(
                    Button::new("sample-leave").small().primary().label("Leave the demo").on_click(|_, window, cx| {
                        window.close_all_dialogs(cx);
                        host::launch(Source::Service { directory: None }, window, cx);
                    }),
                ));
        }
        let making = self.making.is_some();
        let place = self.parent.as_ref().map_or_else(
            || "Choose where to put it.".to_owned(),
            |parent| checkup::tidy(&parent.join(sample::NAME).display().to_string(), self.home.as_deref()),
        );
        view.when(self.node == Some(Tool::Missing), |view| {
            view.child(div().text_color(p.amber).child("Node.js was not found. The test needs it, so install it from nodejs.org first or expect the agent to say so."))
        })
        .child(
            h_flex()
                .gap_3()
                .pl_3()
                .pr_2()
                .py_2()
                .rounded(px(7.))
                .border_1()
                .border_color(p.line_strong)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_xs().text_color(p.faint).child("New folder"))
                        .child(div().text_color(p.text).child(place)),
                )
                .child(
                    Button::new("sample-place")
                        .small()
                        .icon(IconName::Folder)
                        .label("Change")
                        .tooltip("Choose the folder to put it into")
                        .disabled(making)
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                ),
        )
        .child(line("Nothing is overwritten. If a folder with that name is there, the new one gets a number."))
        .children(self.trouble.clone().map(|text| div().text_color(p.coral).child(text)))
        .child(
            h_flex().gap_2().child(
                Button::new("sample-make")
                    .small()
                    .primary()
                    .label(if making { "Making it" } else { "Make it and open it" })
                    .disabled(making || self.parent.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
            ),
        )
    }
}
