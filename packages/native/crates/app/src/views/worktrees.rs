//! Project worktrees: list them, create one, move the open session and remove one.

use banyan_client::api::WorktreeEntry;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Window, div, px};

use crate::state::{AppState, Signal};
use crate::theme::Palette;

enum Loaded {
    Loading,
    Ready(Vec<WorktreeEntry>),
    Failed(SharedString),
}

enum Step {
    Ask,
    Checking,
    Dirty { count: usize },
    Removing,
    Failed(SharedString),
}

enum Mode {
    List,
    New { input: Entity<InputState>, busy: bool, error: Option<SharedString> },
    Confirm { entry: WorktreeEntry, step: Step },
}

struct WorktreesView {
    state: Entity<AppState>,
    project: String,
    loaded: Loaded,
    mode: Mode,
    /// What the last action did. Err is a problem.
    message: Option<Result<SharedString, SharedString>>,
    _input_sub: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

pub fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if state.read(cx).demo.is_some() {
        return state.update(cx, |state, cx| state.notice("Worktrees are not available in the demo.", cx));
    }
    let read = state.read(cx);
    let project = read
        .shown()
        .and_then(|id| read.store.session(id))
        .map(|session| session.info.project.clone())
        .filter(|project| !project.is_empty())
        .or_else(|| {
            read.store
                .projects
                .iter()
                .find(|project| same_directory(&project.canonical, &read.directory))
                .map(|project| project.id.clone())
        });
    let Some(project) = project else {
        return state.update(cx, |state, cx| state.notice("Open a session first to see its worktrees.", cx));
    };
    let state_for_view = state.clone();
    let project_for_view = project.clone();
    let view = cx.new(|cx| {
        let subscriptions =
            vec![cx.subscribe(&state_for_view, |this: &mut WorktreesView, _, signal, cx| match signal {
                Signal::Active | Signal::Focus => {
                    this.message = None;
                    cx.notify();
                }
                Signal::Store(banyan_client::Change::Session(_) | banyan_client::Change::Sessions) => cx.notify(),
                _ => {}
            })];
        WorktreesView {
            state: state_for_view,
            project: project_for_view,
            loaded: Loaded::Loading,
            mode: Mode::List,
            message: None,
            _input_sub: None,
            _subscriptions: subscriptions,
        }
    });
    view.update(cx, |view, cx| view.load(cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        dialog
            .title("Worktrees")
            .shadow(Vec::new())
            .close_button(true)
            .on_ok(|_, _, _| false)
            .w((window.viewport_size().width - px(48.)).min(px(620.)))
            .child(view.clone())
    });
}

impl WorktreesView {
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.state.read(cx).api.clone() else {
            self.loaded = Loaded::Failed("Could not list worktrees: the service is not connected.".into());
            cx.notify();
            return;
        };
        self.loaded = Loaded::Loading;
        cx.notify();
        let project = self.project.clone();
        cx.spawn(async move |this, cx| {
            let answer = api.worktree_entries(&project).await;
            this.update(cx, |this, cx| {
                this.loaded = match answer {
                    Ok(entries) => Loaded::Ready(entries),
                    Err(error) => Loaded::Failed(format!("Could not list worktrees: {error}").into()),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn new_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Worktree name (optional)"));
        self._input_sub = Some(cx.subscribe(&input, |this: &mut WorktreesView, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.create_worktree(cx);
            }
        }));
        self.mode = Mode::New { input: input.clone(), busy: false, error: None };
        self.message = None;
        window.defer(cx, move |window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
        cx.notify();
    }

    fn create_worktree(&mut self, cx: &mut Context<Self>) {
        let Mode::New { input, busy: false, .. } = &self.mode else { return };
        let name = input.read(cx).value().trim().to_owned();
        let Mode::New { busy, error, .. } = &mut self.mode else { return };
        *busy = true;
        *error = None;
        cx.notify();
        let Some(api) = self.state.read(cx).api.clone() else {
            if let Mode::New { busy, error, .. } = &mut self.mode {
                *busy = false;
                *error = Some("Could not create a worktree: the service is not connected.".into());
            }
            cx.notify();
            return;
        };
        let project = self.project.clone();
        cx.spawn(async move |this, cx| {
            let answer = api.create_worktree(&project, (!name.is_empty()).then_some(name), None).await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(directory) => {
                        this.mode = Mode::List;
                        this.message = Some(Ok(format!("Created the worktree {}.", folder_name(&directory)).into()));
                        this.load(cx);
                    }
                    Err(error) => {
                        if let Mode::New { busy, error: slot, .. } = &mut this.mode {
                            *busy = false;
                            *slot = Some(format!("Could not create the worktree: {error}").into());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn move_session(&mut self, directory: String, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(session) = state.active.clone() else {
            self.message = Some(Err("Open a session first.".into()));
            cx.notify();
            return;
        };
        if state.store.session(&session).is_some_and(|session| session.run.is_live()) {
            self.message = Some(Err("The session is working. Stop it before moving it.".into()));
            cx.notify();
            return;
        }
        let Some(api) = state.api.clone() else {
            self.message = Some(Err("Could not move the session: the service is not connected.".into()));
            cx.notify();
            return;
        };
        let target = directory.clone();
        cx.spawn(async move |this, cx| {
            let answer = api.move_session(&session, &target).await;
            this.update(cx, |this, cx| {
                this.message = Some(match answer {
                    Ok(()) => Ok(format!("Moved the session to {}.", folder_name(&target)).into()),
                    Err(error) => Err(format!("Could not move the session: {error}").into()),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn ask_remove(&mut self, entry: WorktreeEntry, cx: &mut Context<Self>) {
        self.mode = Mode::Confirm { entry, step: Step::Ask };
        self.message = None;
        cx.notify();
    }

    fn check_remove(&mut self, cx: &mut Context<Self>) {
        let Mode::Confirm { entry, step } = &mut self.mode else { return };
        if !matches!(step, Step::Ask) {
            return;
        }
        let directory = entry.directory.clone();
        *step = Step::Checking;
        cx.notify();
        let Some(api) = self.state.read(cx).api.clone() else {
            if let Mode::Confirm { step, .. } = &mut self.mode {
                *step = Step::Failed("Could not check for uncommitted changes: the service is not connected.".into());
            }
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            let answer = api.vcs_status(&directory).await;
            this.update(cx, |this, cx| match answer {
                Ok(files) if files.is_empty() => {
                    this.remove(cx);
                }
                Ok(files) => {
                    if let Mode::Confirm { step, .. } = &mut this.mode {
                        *step = Step::Dirty { count: files.len() };
                    }
                    cx.notify();
                }
                Err(error) => {
                    if let Mode::Confirm { step, .. } = &mut this.mode {
                        *step = Step::Failed(format!("Could not check for uncommitted changes: {error}").into());
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Mode::Confirm { entry, step } = &mut self.mode else { return };
        let force = matches!(step, Step::Dirty { .. });
        let directory = entry.directory.clone();
        *step = Step::Removing;
        cx.notify();
        let Some(api) = self.state.read(cx).api.clone() else {
            if let Mode::Confirm { step, .. } = &mut self.mode {
                *step = Step::Failed("Could not remove the worktree: the service is not connected.".into());
            }
            cx.notify();
            return;
        };
        let project = self.project.clone();
        cx.spawn(async move |this, cx| {
            let answer = api.remove_worktree(&project, &directory, force).await;
            this.update(cx, |this, cx| match answer {
                Ok(()) => {
                    this.mode = Mode::List;
                    this.message = Some(Ok(format!("Removed the worktree {}.", folder_name(&directory)).into()));
                    this.load(cx);
                }
                Err(error) => {
                    if let Mode::Confirm { step, .. } = &mut this.mode {
                        *step = Step::Failed(format!("Could not remove the worktree: {error}").into());
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::List;
        self._input_sub = None;
        cx.notify();
    }
}

impl Render for WorktreesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        let session = state.active.clone().and_then(|id| state.store.session(&id).cloned());
        let current = session.as_ref().map(|session| session.info.location.directory.clone());
        let running = session.as_ref().is_some_and(|session| session.run.is_live());
        let message = self.message.clone().map(|message| {
            let (text, colour) = match message {
                Ok(text) => (text, p.leaf),
                Err(text) => (text, p.coral),
            };
            div().text_sm().text_color(colour).child(text)
        });
        match &self.mode {
            Mode::List => {
                let list = match &self.loaded {
                    Loaded::Loading => div().text_sm().text_color(p.muted).child("Loading worktrees"),
                    Loaded::Failed(error) => div().text_sm().text_color(p.coral).child(error.clone()),
                    Loaded::Ready(entries) => {
                        if entries.is_empty() {
                            div().text_sm().text_color(p.muted).child("This project has no worktrees yet.")
                        } else {
                            v_flex().gap_2().children(entries.iter().enumerate().map(|(ix, entry)| {
                                let here =
                                    current.as_deref().is_some_and(|current| is_inside(current, &entry.directory));
                                let folder = folder_name(&entry.directory);
                                let path = entry.directory.clone();
                                let remove = entry.clone();
                                let remove_for_click = remove.clone();
                                let directory = entry.directory.clone();
                                let can_remove = entry.strategy.is_some();
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(p.corners.normal)
                                    .border_1()
                                    .border_color(if here { p.accent } else { p.line })
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(Icon::new(IconName::Folder).size(px(14.)).text_color(p.muted))
                                            .child(
                                                div().text_sm().font_weight(gpui_kit::FontWeight::MEDIUM).child(folder),
                                            )
                                            .when(entry.strategy.is_none(), |row| {
                                                row.child(div().text_xs().text_color(p.faint).child("Main folder"))
                                            })
                                            .when(here, |row| {
                                                row.child(div().text_xs().text_color(p.accent).child("Open session"))
                                            }),
                                    )
                                    .child(div().text_xs().text_color(p.muted).truncate().child(path))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .when(!here && session.is_some(), |row| {
                                                row.child(
                                                    Button::new(SharedString::from(format!("worktree-move-{ix}")))
                                                        .small()
                                                        .label("Move here")
                                                        .disabled(running)
                                                        .tooltip(if running {
                                                            "Stop the session before moving it"
                                                        } else {
                                                            "Move the open session to this worktree"
                                                        })
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.move_session(directory.clone(), cx)
                                                        })),
                                                )
                                            })
                                            .when(can_remove, |row| {
                                                row.child(
                                                    Button::new(SharedString::from(format!("worktree-remove-{ix}")))
                                                        .small()
                                                        .label("Remove")
                                                        .disabled(here)
                                                        .when(here, |button| {
                                                            button.tooltip("Move the open session out of it first")
                                                        })
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.ask_remove(remove_for_click.clone(), cx)
                                                        })),
                                                )
                                            }),
                                    )
                            }))
                        }
                    }
                };
                let mut column = v_flex().gap_3().child(list);
                if running {
                    column = column.child(
                        div().text_xs().text_color(p.muted).child("The session is working. Stop it before moving it."),
                    );
                }
                if let Some(message) = message {
                    column = column.child(message);
                }
                column.child(
                    h_flex().child(
                        Button::new("worktree-new")
                            .small()
                            .label("New worktree")
                            .on_click(cx.listener(|this, _, window, cx| this.new_worktree(window, cx))),
                    ),
                )
            }
            Mode::New { input, busy, error } => {
                let mut column = v_flex()
                    .gap_2()
                    .child(div().text_sm().child("New worktree"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child("Leave the name empty to let the service choose one."),
                    )
                    .child(Input::new(input));
                if let Some(error) = error {
                    column = column.child(div().text_sm().text_color(p.coral).child(error.clone()));
                }
                column.child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("worktree-create")
                                .primary()
                                .small()
                                .label(if *busy { "Creating" } else { "Create" })
                                .disabled(*busy)
                                .on_click(cx.listener(|this, _, _, cx| this.create_worktree(cx))),
                        )
                        .child(
                            Button::new("worktree-new-cancel")
                                .small()
                                .label("Cancel")
                                .disabled(*busy)
                                .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                        ),
                )
            }
            Mode::Confirm { entry, step } => {
                let folder = folder_name(&entry.directory);
                let mut column =
                    v_flex().gap_2().child(div().text_sm().child(format!("Remove the worktree {folder}?")));
                match step {
                    Step::Ask => {
                        column = column
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child("The folder will be deleted from this computer."),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("worktree-remove-confirm")
                                            .small()
                                            .label("Remove")
                                            .on_click(cx.listener(|this, _, _, cx| this.check_remove(cx))),
                                    )
                                    .child(
                                        Button::new("worktree-remove-cancel")
                                            .small()
                                            .label("Cancel")
                                            .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                                    ),
                            );
                    }
                    Step::Checking => {
                        column =
                            column.child(div().text_sm().text_color(p.muted).child("Checking for uncommitted changes"));
                    }
                    Step::Dirty { count } => {
                        let files = if *count == 1 { "1 file has".to_owned() } else { format!("{count} files have") };
                        column = column
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(p.amber)
                                    .child(format!("{files} uncommitted changes and would be lost.")),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("worktree-remove-force")
                                            .small()
                                            .label("Remove anyway")
                                            .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                                    )
                                    .child(
                                        Button::new("worktree-remove-force-cancel")
                                            .small()
                                            .label("Cancel")
                                            .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                                    ),
                            );
                    }
                    Step::Removing => {
                        column = column.child(div().text_sm().text_color(p.muted).child("Removing the worktree"));
                    }
                    Step::Failed(error) => {
                        column = column.child(div().text_sm().text_color(p.coral).child(error.clone())).child(
                            Button::new("worktree-remove-back")
                                .small()
                                .label("Back")
                                .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                        );
                    }
                }
                column
            }
        }
    }
}

fn folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().filter(|name| !name.is_empty()).unwrap_or(path).to_owned()
}

fn same_directory(left: &str, right: &str) -> bool {
    normalize(left) == normalize(right)
}

/// Whether a folder is `parent` or somewhere below it.
fn is_inside(folder: &str, parent: &str) -> bool {
    let (folder, parent) = (normalize(folder), normalize(parent));
    folder.strip_prefix(&parent).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn normalize(path: &str) -> String {
    let mut text = path.trim().replace('\\', "/");
    while text.len() > 1 && text.ends_with('/') {
        text.pop();
    }
    if cfg!(windows) { text.to_ascii_lowercase() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_come_from_both_separators() {
        assert_eq!(folder_name("/home/me/project"), "project");
        assert_eq!(folder_name(r"C:\work\project\"), "project");
        assert_eq!(folder_name("project"), "project");
        assert_eq!(folder_name("/"), "/");
    }

    #[test]
    fn directories_match_across_separators() {
        assert!(same_directory(r"C:\Work\Project\", "c:/work/project"));
        assert!(!same_directory("/work/project", "/work/other"));
        assert!(is_inside("/work/project/src", "/work/project/"));
        assert!(!is_inside("/work/project-two", "/work/project"));
    }
}
