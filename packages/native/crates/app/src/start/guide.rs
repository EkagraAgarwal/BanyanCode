//! Set up BanyanCode: four steps from a fresh install to a first session, ticked from the real state.

use std::collections::BTreeSet;

use banyan_client::checkup::{self, Folder, Tool};
use banyan_client::store::Change;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{Icon, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, Global, PathPromptOptions, Role, SharedString, Subscription, Window,
    div, px,
};

use super::doctor::command;
use super::{Command, Piece, doctor, host, on};
use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal, Source};
use crate::theme::Palette;
use crate::views::sessions::choose_project;

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Set up BanyanCode",
        about: "Four steps: the service, a model provider, a project folder and a first session.",
        run: open,
    }],
    begin: Some(begin),
    ..Piece::new("guide", "First steps", "Opens once by itself and walks you from a fresh install to a first session.")
});

const SHOWN: &str = "guide:done";

/// Small first tasks. All of them only read.
const PROMPTS: [(&str, &str); 3] = [
    (
        "Explain this project",
        "Explain what this project does and how its main parts fit together. Only read, do not change any files.",
    ),
    (
        "Find a place to start",
        "Which five files should a newcomer to this project read first, in what order, and why? Only read, do not change any files.",
    ),
    (
        "Look for one small mistake",
        "Look for one small, clear mistake in this project. Show me where it is and how you would fix it. Only read, do not change any files.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Service,
    Provider,
    Folder,
    Session,
}

impl Step {
    const ALL: [Self; 4] = [Self::Service, Self::Provider, Self::Folder, Self::Session];

    fn title(self) -> &'static str {
        match self {
            Self::Service => "Start the service",
            Self::Provider => "Connect a model provider",
            Self::Folder => "Choose a project folder",
            Self::Session => "Start a first session",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Progress {
    Done,
    /// The first step that is neither done nor skipped.
    Now,
    Later,
    Skipped,
}

impl Progress {
    fn word(self) -> &'static str {
        match self {
            Self::Done => "Done",
            Self::Now => "Now",
            Self::Later => "Later",
            Self::Skipped => "Skipped",
        }
    }
}

/// What the steps are judged by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Seen {
    live: bool,
    providers: usize,
    models: usize,
    folder: Option<Folder>,
    /// The user picked this folder in the app before.
    chosen: bool,
    /// It is the home folder itself, which holds far more than a project.
    home: bool,
    sessions: bool,
}

impl Seen {
    fn done(&self, step: Step) -> bool {
        match step {
            Step::Service => self.live,
            Step::Provider => self.live && self.providers > 0 && self.models > 0,
            Step::Folder => match self.folder {
                None | Some(Folder::Missing) => false,
                Some(Folder::Ready | Folder::Unborn) => self.chosen || !self.home,
                Some(Folder::Plain | Folder::Refused | Folder::Unsure) => self.chosen,
            },
            Step::Session => self.live && self.sessions,
        }
    }
}

fn progress(seen: &Seen, skipped: &BTreeSet<Step>) -> [(Step, Progress); 4] {
    let mut current = false;
    Step::ALL.map(|step| {
        let progress = if seen.done(step) {
            Progress::Done
        } else if skipped.contains(&step) {
            Progress::Skipped
        } else if current {
            Progress::Later
        } else {
            current = true;
            Progress::Now
        };
        (step, progress)
    })
}

/// Which step shows its details: the one the user opened, else the current one.
fn unfolded(steps: &[(Step, Progress); 4], picked: Option<Option<Step>>) -> Option<Step> {
    picked.unwrap_or_else(|| steps.iter().find(|(_, progress)| *progress == Progress::Now).map(|(step, _)| *step))
}

fn intro(steps: &[(Step, Progress); 4]) -> &'static str {
    let is = |wanted| steps.iter().filter(|(_, progress)| *progress == wanted).count();
    match (is(Progress::Done), is(Progress::Now)) {
        (4, _) => "All four steps are done. F1 opens this again.",
        (_, 0) => "You skipped the rest. Come back to it with F1 at any time.",
        _ => "Each step ticks itself when it is done. Close this at any time, F1 opens it again.",
    }
}

/// Set when the guide restarts the app and should show again afterwards.
struct Reopen;

impl Global for Reopen {}

fn begin(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if cx.has_global::<Reopen>() {
        cx.remove_global::<Reopen>();
        return open(state, window, cx);
    }
    // The demo needs no setup, and a switch turned on in settings should not cover them.
    if state.read(cx).demo.is_some() || Settings::get(cx).start_seen.contains(SHOWN) || window.has_active_dialog(cx) {
        return;
    }
    open(state, window, cx);
}

pub struct Guide {
    state: Entity<AppState>,
    seen: Seen,
    installed: Option<Tool>,
    home: Option<String>,
    skipped: BTreeSet<Step>,
    /// Some once the user opened or folded a step by hand.
    picked: Option<Option<Step>>,
    /// The folder `seen.folder` speaks of.
    directory: String,
    /// The answer to the last question for providers. None while waiting.
    listed: Option<Result<(), SharedString>>,
    _subscriptions: Vec<Subscription>,
}

pub fn open(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    Settings::change(cx, |settings| {
        settings.start_seen.insert(SHOWN.to_owned());
    });
    let view = cx.new(|cx| Guide::new(state.clone(), window, cx));
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        dialog
            .title("Set up BanyanCode")
            .w((size.width - px(48.)).min(px(640.)))
            .margin_top((size.height * 0.1).min(px(90.)))
            .child(div().max_h(size.height - px(170.)).flex().flex_col().child(view.clone()))
    });
}

/// Puts a message into the chat input of a new session. The user sends it.
pub fn suggest(state: &Entity<AppState>, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let (state, text) = (state.clone(), text.into());
    Settings::change(cx, |settings| settings.show_chat = true);
    window.close_all_dialogs(cx);
    // The closing dialog hands focus back first, then the chat input takes it.
    window.defer(cx, move |_, cx| {
        state.update(cx, |state, cx| {
            state.close(cx);
            cx.emit(Signal::Ask(text));
        });
    });
}

impl Guide {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Connection => this.look(cx),
                Signal::Active | Signal::Store(Change::Catalog | Change::Sessions) => this.read(cx),
                _ => {}
            }),
            // Coming back from the terminal is when something has changed.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.look(cx);
                }
            }),
            cx.observe_global::<Settings>(|this, cx| this.read(cx)),
        ];
        let mut guide = Self {
            state,
            seen: Seen::default(),
            installed: None,
            home: checkup::home(),
            skipped: BTreeSet::new(),
            picked: None,
            directory: String::new(),
            listed: None,
            _subscriptions: subscriptions,
        };
        guide.look(cx);
        guide
    }

    /// Asks this computer and the service again.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.directory.clear();
        self.read(cx);
        if self.seen.live {
            return self.list(cx);
        }
        self.listed = None;
        let installed = checkup::installed();
        cx.spawn(async move |this, cx| {
            let installed = installed.await;
            this.update(cx, |this, cx| {
                this.installed = Some(installed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn look_at_folder(&self, cx: &mut Context<Self>) {
        let directory = self.directory.clone();
        let folder = checkup::folder(directory.clone());
        cx.spawn(async move |this, cx| {
            let folder = folder.await;
            this.update(cx, |this, cx| {
                // Another folder may have been chosen meanwhile.
                if this.directory == directory {
                    this.update_seen(Seen { folder: Some(folder), ..this.seen }, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Fetches the providers again, because the app only lists them when it connects.
    fn list(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(api) = &state.api else { return };
        let (providers, models) = (api.providers(&state.directory), api.models(&state.directory));
        cx.spawn(async move |this, cx| {
            let answer = async { Ok::<_, banyan_client::ApiError>((providers.await?, models.await?)) }.await;
            this.update(cx, |this, cx| {
                this.listed = Some(match answer {
                    Ok((providers, models)) => {
                        this.state.update(cx, |state, cx| {
                            state.store.providers = providers;
                            state.store.models = models;
                            cx.emit(Signal::Store(Change::Catalog));
                        });
                        Ok(())
                    }
                    Err(error) => Err(error.to_string().into()),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let moved = state.directory != self.directory;
        let seen = Seen {
            live: state.connection == Connection::Live,
            providers: state.store.providers.len(),
            models: state.store.models.iter().filter(|model| model.enabled).count(),
            folder: self.seen.folder,
            chosen: Settings::get(cx).recent.contains(&state.directory),
            home: self.home.as_ref() == Some(&state.directory),
            sessions: !state.store.roots().is_empty(),
        };
        if moved {
            self.directory = state.directory.clone();
            self.look_at_folder(cx);
        }
        self.update_seen(seen, cx);
    }

    fn update_seen(&mut self, seen: Seen, cx: &mut Context<Self>) {
        // A step opened by hand folds once it gets done, so the next one shows.
        if let Some(Some(step)) = self.picked
            && !self.seen.done(step)
            && seen.done(step)
        {
            self.picked = None;
        }
        self.seen = seen;
        cx.notify();
    }

    fn choose(&mut self, directory: String, cx: &mut Context<Self>) {
        choose_project(&self.state, directory, cx);
        self.picked = None;
        self.look(cx);
    }

    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            let answer = picked.await;
            this.update(cx, |this, cx| match answer {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.choose(path.display().to_string(), cx);
                    }
                }
                Ok(Err(error)) => {
                    let text = format!("The folder window did not open: {error}");
                    this.state.update(cx, |state, cx| state.notice(text, cx));
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn skip(&mut self, step: Step, cx: &mut Context<Self>) {
        self.skipped.insert(step);
        self.picked = None;
        cx.notify();
    }

    fn row(
        &self,
        ix: usize,
        (step, progress): (Step, Progress),
        shown: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (tone, mark) = match progress {
            Progress::Done => (p.leaf, Icon::new(IconName::Check).xsmall().into_any_element()),
            Progress::Now => (p.lime, (ix + 1).to_string().into_any_element()),
            Progress::Later | Progress::Skipped => (p.faint, (ix + 1).to_string().into_any_element()),
        };
        let header = h_flex()
            .id(("guide-step", ix))
            .role(Role::Button)
            .aria_label(format!("Step {}, {}, {}", ix + 1, step.title(), progress.word()))
            .aria_expanded(shown)
            .tab_index(0)
            .px_3()
            .py_2()
            .gap_3()
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .focus_visible(|row| row.bg(p.lifted))
            .child(
                div()
                    .flex_none()
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(tone)
                    .text_xs()
                    .text_color(tone)
                    .child(mark),
            )
            .child(div().flex_1().min_w_0().text_sm().font_weight(FontWeight::MEDIUM).child(step.title()))
            .child(div().flex_none().text_sm().text_color(tone).child(progress.word()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picked = Some((!shown).then_some(step));
                cx.notify();
            }));
        v_flex()
            .child(header)
            .when(shown, |row| {
                let skip = matches!(progress, Progress::Now | Progress::Later).then(|| {
                    Button::new("guide-skip")
                        .ghost()
                        .small()
                        .label("Skip this step")
                        .on_click(cx.listener(move |this, _, _, cx| this.skip(step, cx)))
                });
                let (body, buttons) = match step {
                    Step::Service => self.service(p, cx),
                    Step::Provider => self.provider(p, cx),
                    Step::Folder => self.folder(p, cx),
                    Step::Session => self.session(p, cx),
                };
                row.child(
                    v_flex()
                        .pl(px(46.))
                        .pr_3()
                        .pb_3()
                        .gap_3()
                        .text_sm()
                        .text_color(p.muted)
                        .children(body)
                        .when(!buttons.is_empty() || skip.is_some(), |body| {
                            body.child(h_flex().flex_wrap().gap_2().children(buttons).children(skip))
                        }),
                )
            })
            .into_any_element()
    }

    fn service(&self, p: Palette, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<Button>) {
        let again = |cx: &mut Context<Self>| {
            Button::new("guide-connect")
                .small()
                .primary()
                .label("Try again")
                .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.connect(cx))))
        };
        let why = "The BanyanCode service runs your agents in the background. This app shows what they do.";
        let missing = self.installed == Some(Tool::Missing);
        match self.state.read(cx).connection.clone() {
            Connection::Live => (vec![say("This app is connected to the BanyanCode service.")], vec![]),
            Connection::Starting(step) => (vec![say(why), say(step)], vec![]),
            Connection::Demo => (
                vec![say(why), say("You are looking at the demo, which uses no service. Leave it to set up the real one.")],
                vec![Button::new("guide-leave").small().primary().label("Leave the demo").on_click(|_, window, cx| {
                    cx.set_global(Reopen);
                    window.close_all_dialogs(cx);
                    host::launch(Source::Service { directory: None }, window, cx);
                })],
            ),
            Connection::Failed(_) if missing => (
                vec![
                    say(why),
                    say("The banyancode command is not installed yet. Run this in a terminal. It needs Node.js, which brings npm."),
                    command("guide-install", checkup::INSTALL, p, cx).into_any_element(),
                    say("Then press Try again, and this app starts the service. If you installed Node.js just now, restart this app first."),
                ],
                vec![again(cx)],
            ),
            Connection::Failed(reason) | Connection::Lost(reason) => (
                vec![
                    say(reason),
                    say("Press Try again, or run this in a terminal to see what it says."),
                    command("guide-start", checkup::START, p, cx).into_any_element(),
                ],
                vec![again(cx)],
            ),
        }
    }

    fn provider(&self, p: Palette, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<Button>) {
        let Seen { live, providers, models, .. } = self.seen;
        if !live {
            return (vec![say("This step needs the service, so finish step 1 first.")], vec![]);
        }
        if self.seen.done(Step::Provider) {
            let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
            let text = format!("Ready to use: {} from {}.", count(models, "model"), count(providers, "provider"));
            return (vec![say(text)], vec![]);
        }
        let trouble = match &self.listed {
            None => return (vec![say("Asking the service which models you can use.")], vec![]),
            Some(Err(reason)) => Some(say(reason.clone())),
            Some(Ok(())) => None,
        };
        let again = Button::new("guide-list").small().primary().label("Check again").on_click(cx.listener(|this, _, _, cx| {
            this.listed = None;
            this.look(cx);
        }));
        let body = [
                say("An agent needs a model, and models come from a provider. You need an account or a key with one of them."),
                say("Run this in a terminal and answer its questions. Your key goes to BanyanCode, not to this app."),
                command("guide-login", checkup::LOGIN, p, cx).into_any_element(),
            ];
        (trouble.into_iter().chain(body).collect(), vec![again])
    }

    fn folder(&self, p: Palette, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<Button>) {
        let state = self.state.read(cx);
        let (directory, demo) = (state.directory.clone(), state.demo.is_some());
        if demo {
            return (vec![say("The demo's project is made up. Leave the demo in step 1 to choose your own.")], vec![]);
        }
        let mut body = vec![
            say("Agents read and change files in one folder, the project. Choose the one you want to work on."),
            div().text_color(p.text).child(checkup::tidy(&directory, self.home.as_deref())).into_any_element(),
        ];
        let warn = |text: &'static str| {
            h_flex()
                .items_start()
                .gap_2()
                .text_color(p.amber)
                .child(Icon::new(IconName::TriangleAlert).small().mt(px(2.)))
                .child(div().flex_1().min_w_0().child(text))
                .into_any_element()
        };
        if self.seen.home {
            body.push(warn("This is your home folder. Choose a project inside it, so agents do not look through everything you have."));
        }
        match self.seen.folder {
            Some(Folder::Missing) => body.push(warn("This folder is not there any more. Choose another one.")),
            Some(Folder::Plain) => {
                body.push(warn("This is not a git repository. Review and undo need git, so they do not work here. To make it one, run this in the folder."));
                body.push(command("guide-git", checkup::GIT_INIT, p, cx).into_any_element());
            }
            Some(Folder::Unborn) => {
                body.push(warn("Nothing is committed here yet. Make a first commit, so you can see what agents change."));
            }
            Some(Folder::Refused) => {
                body.push(warn("Git does not open this folder, because another account on this computer owns it. Review and undo need git."));
            }
            Some(Folder::Unsure) => body.push(warn("Git was not found. Review and undo need it. Install it from git-scm.com.")),
            Some(Folder::Ready) | None => {}
        }
        let done = self.seen.done(Step::Folder);
        let mut buttons = vec![
            Button::new("guide-folder")
                .small()
                .when(!done, |button| button.primary())
                .label("Choose a folder")
                .on_click(cx.listener(|this, _, _, cx| this.pick_folder(cx))),
        ];
        if !done && !self.seen.home && !matches!(self.seen.folder, None | Some(Folder::Missing)) {
            buttons.push(
                Button::new("guide-keep")
                    .small()
                    .label("Use this one")
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(directory.clone(), cx))),
            );
        }
        (body, buttons)
    }

    fn session(&self, p: Palette, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<Button>) {
        if self.state.read(cx).demo.is_some() {
            return (vec![say("The demo answers from a script. Leave it in step 1 to talk to a real agent.")], vec![]);
        }
        if !self.seen.live {
            return (vec![say("This step needs the service, so finish step 1 first.")], vec![]);
        }
        let prompts = PROMPTS.iter().enumerate().map(|(ix, (label, text))| {
            let state = self.state.clone();
            v_flex()
                .id(("guide-prompt", ix))
                .role(Role::Button)
                .aria_label(*label)
                .tab_index(0)
                .px_3()
                .py_2()
                .rounded(px(7.))
                .border_1()
                .border_color(p.line_strong)
                .cursor_pointer()
                .hover(|row| row.bg(p.lifted))
                .focus_visible(|row| row.bg(p.lifted))
                .child(div().text_color(p.text).font_weight(FontWeight::MEDIUM).child(*label))
                .child(*text)
                .on_click(move |_, window, cx| suggest(&state, *text, window, cx))
                .into_any_element()
        });
        let intro = say("Pick one to put it into the chat. Nothing is sent until you press enter, and all three only ask the agent to read.");
        (std::iter::once(intro).chain(prompts).collect(), vec![])
    }
}

fn say(text: impl Into<SharedString>) -> AnyElement {
    div().child(text.into()).into_any_element()
}

impl Render for Guide {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let steps = progress(&self.seen, &self.skipped);
        let shown = unfolded(&steps, self.picked);
        let demo = self.state.read(cx).demo.is_some();
        let rows: Vec<_> = steps
            .into_iter()
            .enumerate()
            .map(|(ix, step)| self.row(ix, step, shown == Some(step.0), p, cx))
            .collect();
        v_flex()
            .min_h_0()
            .gap_3()
            .child(div().text_sm().text_color(p.muted).child(intro(&steps)))
            .child(v_flex().id("guide-steps").flex_1().min_h_0().overflow_y_scroll().gap_1().children(rows))
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .pt_3()
                    .gap_2()
                    .border_t_1()
                    .border_color(p.line)
                    .when(!demo, |row| {
                        row.child(Button::new("guide-demo").small().label("Look at a demo instead").on_click(
                            |_, window, cx| {
                                window.close_all_dialogs(cx);
                                host::launch(Source::Demo, window, cx);
                            },
                        ))
                    })
                    .when(on("doctor", cx), |row| {
                        let state = self.state.clone();
                        row.child(Button::new("guide-doctor").ghost().small().label("Check my setup").on_click(
                            move |_, window, cx| {
                                window.close_all_dialogs(cx);
                                doctor::open(&state, window, cx);
                            },
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("guide-close")
                            .ghost()
                            .small()
                            .label("Close")
                            .on_click(|_, window, cx| window.close_all_dialogs(cx)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Progress::{Done, Later, Now, Skipped};

    fn states(seen: &Seen, skipped: &[Step]) -> [Progress; 4] {
        progress(seen, &skipped.iter().copied().collect()).map(|(_, progress)| progress)
    }

    fn ready() -> Seen {
        Seen {
            live: true,
            providers: 1,
            models: 3,
            folder: Some(Folder::Ready),
            chosen: false,
            home: false,
            sessions: true,
        }
    }

    #[test]
    fn a_fresh_install_starts_at_the_service() {
        assert_eq!(states(&Seen::default(), &[]), [Now, Later, Later, Later]);
    }

    #[test]
    fn steps_tick_from_what_is_there_in_any_order() {
        assert_eq!(states(&ready(), &[]), [Done; 4]);
        assert_eq!(states(&Seen { live: false, ..ready() }, &[]), [Now, Later, Done, Later]);
        assert_eq!(states(&Seen { providers: 0, models: 0, ..ready() }, &[]), [Done, Now, Done, Done]);
        assert_eq!(states(&Seen { models: 0, ..ready() }, &[])[1], Now, "a provider without a model is no use");
        assert_eq!(states(&Seen { sessions: false, ..ready() }, &[]), [Done, Done, Done, Now]);
    }

    #[test]
    fn a_folder_without_git_counts_only_when_chosen() {
        let with = |folder, chosen, home| Seen { folder: Some(folder), chosen, home, ..ready() }.done(Step::Folder);
        assert!(!with(Folder::Plain, false, false));
        assert!(with(Folder::Plain, true, false));
        assert!(with(Folder::Ready, false, false));
        // Some people keep their home folder in git, which does not make it a project.
        assert!(!with(Folder::Ready, false, true));
        assert!(!with(Folder::Missing, true, false));
        assert!(!Seen { folder: None, chosen: true, ..ready() }.done(Step::Folder));
    }

    #[test]
    fn skipping_moves_on_and_a_skipped_step_can_still_be_done() {
        let empty = Seen::default();
        assert_eq!(states(&empty, &[Step::Service]), [Skipped, Now, Later, Later]);
        assert_eq!(states(&empty, &Step::ALL), [Skipped; 4]);
        assert_eq!(states(&Seen { live: true, ..empty }, &[Step::Service])[0], Done);
    }

    #[test]
    fn the_current_step_unfolds_until_the_user_picks_one() {
        let steps = progress(&Seen::default(), &BTreeSet::new());
        assert_eq!(unfolded(&steps, None), Some(Step::Service));
        assert_eq!(unfolded(&steps, Some(Some(Step::Session))), Some(Step::Session));
        assert_eq!(unfolded(&steps, Some(None)), None);
        assert_eq!(unfolded(&progress(&ready(), &BTreeSet::new()), None), None);
    }

    #[test]
    fn the_first_prompts_only_read() {
        for (label, text) in PROMPTS {
            assert!(!label.is_empty() && text.ends_with("Only read, do not change any files."));
        }
    }
}
