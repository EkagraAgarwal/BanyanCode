//! Commit, push and open a pull request with the user's own git and gh, each after a yes.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Window, div, px};

use super::{Review, git, words};
use crate::theme::Palette;

pub(super) struct Ship {
    pub(super) message: Entity<InputState>,
    working: Option<&'static str>,
    /// What the last command printed, and whether it succeeded.
    pub(super) output: Option<(bool, SharedString)>,
}

impl Ship {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Review>) -> Self {
        let message = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message"));
        Self { message, working: None, output: None }
    }
}

#[derive(Clone)]
enum Step {
    Commit { paths: Vec<String>, message: String },
    Push,
    PullRequest,
}

/// Which button was pressed; the commit's files and message are read when it is.
#[derive(Clone, Copy)]
enum Ask {
    Commit,
    Push,
    PullRequest,
}

impl Review {
    /// Files marked seen, or with every remaining piece kept.
    fn chosen(&self) -> Vec<usize> {
        (0..self.files.len())
            .filter(|&ix| {
                let file = &self.files[ix];
                let mut left = file.hunks.iter().filter(|hunk| !self.marks.undone.contains_key(&hunk.id)).peekable();
                // A file whose every piece was undone has nothing left to commit.
                if left.peek().is_none() && !file.hunks.is_empty() {
                    return false;
                }
                self.is_seen(file) || (left.peek().is_some() && left.all(|hunk| self.marks.kept.contains(&hunk.id)))
            })
            .collect()
    }

    fn suggest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut picked = self.chosen();
        if picked.is_empty() {
            picked = (0..self.files.len()).collect();
        }
        let files: Vec<_> = picked
            .into_iter()
            .map(|ix| {
                let file = &self.files[ix];
                (file.path.as_str(), file.status, file.additions, file.deletions)
            })
            .collect();
        let line = words::commit_line(&files);
        self.ship.message.update(cx, |input, cx| input.set_value(line, window, cx));
    }

    /// Says exactly what will run and waits for a yes.
    fn confirm(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        let (title, ok, detail, step) = match ask {
            Ask::Commit => {
                let message = self.ship.message.read(cx).value().trim().to_owned();
                let paths: Vec<String> = self.chosen().into_iter().map(|ix| self.files[ix].path.clone()).collect();
                if paths.is_empty() {
                    return self.say("Mark files as seen, or keep all their pieces, to choose what to commit.", cx);
                }
                if message.is_empty() {
                    return self.say("Write a commit message first, or press Suggest.", cx);
                }
                let detail = format!(
                    "Stage and commit only these files, as they are on disk, with the message \"{message}\":\n{}",
                    listed(&paths)
                );
                ("Commit these files?", "Commit", detail, Step::Commit { paths, message })
            }
            Ask::Push => (
                "Push this branch?",
                "Push",
                "Runs \"git push -u origin HEAD\": sends the current branch and its commits to the remote named origin."
                    .to_owned(),
                Step::Push,
            ),
            Ask::PullRequest => (
                "Open a pull request?",
                "Open",
                "Runs \"gh pr create --fill --web\": opens your browser with the title and text filled from the commits. Nothing is created until you submit it there."
                    .to_owned(),
                Step::PullRequest,
            ),
        };
        let demo = self.state.read(cx).demo.is_some();
        let detail: SharedString =
            if demo { format!("{detail}\n\nThis is the demo, so nothing will run.") } else { detail }.into();
        let review = cx.weak_entity();
        let (title, ok): (SharedString, SharedString) = (title.to_owned().into(), ok.to_owned().into());
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let review = review.clone();
            let step = step.clone();
            dialog
                .confirm()
                .shadow(Vec::new())
                .title(title.clone())
                .description(detail.clone())
                .ok_text(ok.clone())
                .on_ok(move |_, window, cx| {
                    review.update(cx, |this, cx| this.execute(step.clone(), window, cx)).ok();
                    true
                })
        });
    }

    fn say(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.notice(text, cx));
    }

    fn execute(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.demo.is_some() {
            return self.say("Not available in the demo: nothing was run.", cx);
        }
        let dir = state.directory.clone();
        // A result that lands after a session switch belongs to the session that asked.
        let asked_in = self.session.clone();
        let committing = matches!(step, Step::Commit { .. });
        self.ship.working = Some(match step {
            Step::Commit { .. } => "Committing",
            Step::Push => "Pushing",
            Step::PullRequest => "Opening the pull request",
        });
        self.ship.output = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    match step {
                        Step::Commit { paths, message } => git::commit(&dir, &paths, &message),
                        Step::Push => git::push(&dir),
                        Step::PullRequest => git::pull_request(&dir),
                    }
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                if this.session != asked_in {
                    this.ship.working = None;
                    return;
                }
                this.ship.working = None;
                this.ship.output = Some(match done {
                    Ok(said) => (true, said.into()),
                    Err(said) => (false, said.into()),
                });
                if committing && this.ship.output.as_ref().is_some_and(|out| out.0) {
                    // The message is in the history now; keeping it invites a second use.
                    this.ship.message.update(cx, |input, cx| input.set_value("", window, cx));
                    this.reload(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn ship_bar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen().len();
        let busy = self.ship.working.is_some();
        let step = |id: &'static str, label: String, ask: Ask, off: bool, cx: &mut Context<Self>| {
            Button::new(id)
                .xsmall()
                .label(label)
                .disabled(off || busy)
                .on_click(cx.listener(move |this, _, window, cx| this.confirm(ask, window, cx)))
        };
        let label = match chosen {
            0 => "Commit".to_owned(),
            1 => "Commit 1 file".to_owned(),
            n => format!("Commit {n} files"),
        };
        let commit = step("commit", label, Ask::Commit, false, cx).primary();
        v_flex()
            .flex_none()
            .border_t_1()
            .border_color(p.line)
            .bg(p.raised)
            .when_some(self.ship.output.clone(), |bar, (ok, text)| {
                bar.child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .px_3()
                        .pt_1()
                        .child(
                            div()
                                .id("ship-output")
                                .flex_1()
                                .min_w_0()
                                .max_h(px(90.))
                                .overflow_y_scroll()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(if ok { p.muted } else { p.coral })
                                .child(if text.is_empty() { "Done.".into() } else { text }),
                        )
                        .child(Button::new("close-output").ghost().xsmall().label("Hide").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.ship.output = None;
                                cx.notify();
                            },
                        ))),
                )
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .child(div().flex_1().min_w(px(160.)).child(Input::new(&self.ship.message).small()))
                    .child(
                        Button::new("suggest")
                            .ghost()
                            .xsmall()
                            .label("Suggest")
                            .tooltip("Write a message from the file names")
                            .on_click(cx.listener(|this, _, window, cx| this.suggest(window, cx))),
                    )
                    .child(commit)
                    .child(step("push", "Push".into(), Ask::Push, false, cx))
                    .child(step("pull-request", "Open pull request".into(), Ask::PullRequest, false, cx))
                    .when_some(self.ship.working, |row, what| {
                        row.child(div().text_xs().text_color(p.amber).child(what))
                    }),
            )
    }
}

fn listed(paths: &[String]) -> String {
    let mut text = paths.iter().take(12).cloned().collect::<Vec<_>>().join("\n");
    if paths.len() > 12 {
        text.push_str(&format!("\nand {} more", paths.len() - 12));
    }
    text
}
