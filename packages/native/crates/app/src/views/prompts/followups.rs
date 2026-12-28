//! Next prompts: what to say once the agent stops, from plain rules over what it did.

use std::path::PathBuf;
use std::time::Duration;

use banyan_client::model::Message;
use banyan_client::prompts as files;
use banyan_client::prompts::followups::{self as logic, Kind, Suggestion, Told};
use banyan_client::{Change, Id};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Context, Entity, SharedString, Subscription, Task, Window, div, px};

use super::{Desk, DeskEvent, kit};
use crate::state::{AppState, Signal};
use crate::theme::Palette;

pub const TOOL: Option<super::Tool> = Some(super::Tool {
    id: "followups",
    name: "Next prompts",
    about: "Suggests what to say once the agent stops: a failure to fix, a question to answer, changes nobody checked.",
    group: super::Group::Next,
    open: |desk, window, cx| {
        let desk = desk.clone();
        cx.new(|cx| View::new(desk, window, cx)).into()
    },
});

/// The last events of a run come close together, so they are read once.
const SETTLE: Duration = Duration::from_millis(200);

/// What the page can say about the shown session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    NoSession,
    Working,
    Reading,
    Done,
}

struct View {
    desk: Entity<Desk>,
    state: Entity<AppState>,
    look: Look,
    /// Whether subagents still work although the session itself is done.
    helpers: usize,
    found: Vec<Suggestion>,
    hidden: rustc_hash::FxHashSet<Kind>,
    /// Where the hidden kinds were read from.
    hidden_in: Option<PathBuf>,
    open: rustc_hash::FxHashSet<Kind>,
    problem: Option<SharedString>,
    reading: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// The shown session and everything below it, parents first.
fn below(state: &AppState) -> Vec<Id> {
    let mut family: Vec<Id> = state.shown().cloned().into_iter().collect();
    let mut ix = 0;
    while ix < family.len() {
        for child in state.store.children(&family[ix]) {
            if !family.contains(&child.info.id) {
                family.push(child.info.id.clone());
            }
        }
        ix += 1;
    }
    family
}

impl View {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = desk.read(cx).state.clone();
        let subscriptions = vec![
            cx.subscribe_in(&desk, window, |this, _, event, _, cx| {
                if matches!(event, DeskEvent::Session) {
                    this.open.clear();
                    this.read(cx);
                }
            }),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Active | Signal::Focus | Signal::Store(Change::Sessions) => this.read(cx),
                Signal::Store(Change::Session(id) | Change::Transcript(id)) if this.concerns(id, cx) => this.read(cx),
                _ => {}
            }),
        ];
        let mut view = Self {
            desk,
            state,
            look: Look::NoSession,
            helpers: 0,
            found: Vec::new(),
            hidden: Default::default(),
            hidden_in: None,
            open: Default::default(),
            problem: None,
            reading: None,
            _subscriptions: subscriptions,
        };
        view.read(cx);
        view
    }

    fn concerns(&self, id: &Id, cx: &gpui_kit::App) -> bool {
        let state = self.state.read(cx);
        let Some(shown) = state.shown() else { return false };
        let mut current = Some(id);
        // A session's parents are few, and a loop in them must not hang the app.
        for _ in 0..32 {
            let Some(id) = current else { return false };
            if id == shown {
                return true;
            }
            current = state.store.session(id).and_then(|session| session.info.parent.as_ref());
        }
        false
    }

    fn turn(&mut self, look: Look, cx: &mut Context<Self>) {
        if self.look != look {
            self.look = look;
            cx.notify();
        }
    }

    /// Looks at the shown session again, away from the UI thread.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.read_hidden(cx);
        let state = self.state.read(cx);
        let run = |id: &Id| state.store.session(id).map(|session| session.run).unwrap_or_default();
        let Some(shown) = state.shown().cloned() else {
            self.reading = None;
            return self.turn(Look::NoSession, cx);
        };
        if run(&shown).is_live() {
            self.reading = None;
            return self.turn(Look::Working, cx);
        }
        if state.store.transcript(&shown).is_none_or(|transcript| !transcript.loaded) {
            self.reading = None;
            return self.turn(Look::Reading, cx);
        }
        if self.look != Look::Done {
            self.turn(Look::Reading, cx);
        }
        self.reading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let Ok((told, directory, run, helpers)) = this.update(cx, |this, cx| {
                let state = this.state.read(cx);
                let family = below(state);
                let run = |id: &Id| state.store.session(id).map(|session| session.run).unwrap_or_default();
                let helpers = family.iter().skip(1).filter(|id| run(id).is_live()).count();
                let told: Vec<(String, Vec<Message>)> = family
                    .iter()
                    .filter_map(|id| {
                        let title = state.store.session(id).and_then(|session| session.info.title.clone());
                        let messages = state.store.transcript(id)?.messages.clone();
                        Some((title.unwrap_or_else(|| "a subagent".to_owned()), messages))
                    })
                    .collect();
                (told, state.directory.clone(), run(&shown), helpers)
            }) else {
                return;
            };
            let found = cx
                .background_executor()
                .spawn(async move {
                    let told: Vec<Told> = told.iter().map(|(title, messages)| Told { title, messages }).collect();
                    logic::suggest(&told, &directory, run)
                })
                .await;
            this.update(cx, |this, cx| {
                this.found = found;
                this.helpers = helpers;
                this.look = Look::Done;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads which kinds this project does not want, when the project is another one.
    fn read_hidden(&mut self, cx: &mut Context<Self>) {
        let path = logic::hidden_path(&self.desk.read(cx).folders(cx));
        if self.hidden_in.as_ref() == Some(&path) {
            return;
        }
        self.hidden_in = Some(path.clone());
        self.hidden.clear();
        let from = path.clone();
        let read = cx.background_executor().spawn(async move { files::load(&path) });
        cx.spawn(async move |this, cx| {
            let text = read.await;
            this.update(cx, |this, cx| {
                if this.hidden_in.as_ref() != Some(&from) {
                    return;
                }
                match text {
                    Ok(text) => this.hidden = logic::hidden(&text.unwrap_or_default()),
                    Err(error) => {
                        this.problem = Some(format!("What you hid before could not be read: {error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn keep_hidden(&mut self, cx: &mut Context<Self>) {
        let (path, text) = (logic::hidden_path(&self.desk.read(cx).folders(cx)), logic::hidden_file(&self.hidden));
        self.problem = None;
        cx.notify();
        let write = cx.background_executor().spawn(async move { files::keep(&path, &text) });
        cx.spawn(async move |this, cx| {
            let Err(error) = write.await else { return };
            this.update(cx, |this, cx| {
                this.problem = Some(format!("This is not kept for next time: {error}").into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn take(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.found.iter().find(|found| found.kind == kind) else { return };
        if found.fresh {
            cx.write_to_clipboard(ClipboardItem::new_string(found.prompt.clone()));
            let note = "Copied. Start a new session and paste it there.";
            return self.desk.update(cx, |desk, cx| desk.say(note, cx));
        }
        let (prompt, asked) = (found.prompt.clone(), kind == Kind::Question);
        self.desk.update(cx, |desk, cx| {
            desk.add(&prompt, window, cx);
            desk.say(
                if asked {
                    "Write your answer after the question, then put it in the chat."
                } else {
                    "It is in the draft. Change what you like, then put it in the chat."
                },
                cx,
            );
        });
    }

    fn card(&self, found: &Suggestion, first: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let kind = found.kind;
        let open = self.open.contains(&kind);
        let id = |what: &str| SharedString::from(format!("{what}-{}", kind.id()));
        let label = if found.fresh { "Copy this" } else { "Use this" };
        let take = Button::new(id("use")).small().label(label).tooltip(if found.fresh {
            "Copy the prompt for a new session"
        } else {
            "Add the prompt to the draft below. Nothing is sent."
        });
        kit::card(p)
            .child(kit::name(found.title.clone()))
            .child(div().min_w_0().text_sm().text_color(p.muted).child(found.why.clone()))
            .when(open, |card| card.child(kit::quote(found.prompt.clone(), p, cx).mt_1()))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .pt_1()
                    .child(
                        if first { take.primary() } else { take.outline() }
                            .on_click(cx.listener(move |this, _, window, cx| this.take(kind, window, cx))),
                    )
                    .child(
                        Button::new(id("fold"))
                            .ghost()
                            .small()
                            .label(if open { "Fold the prompt" } else { "Show the prompt" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.open.remove(&kind) {
                                    this.open.insert(kind);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(id("hide"))
                            .ghost()
                            .small()
                            .label("Not useful")
                            .tooltip(format!("Stop suggesting this kind in this project: {}", kind.name()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.hidden.insert(kind);
                                this.keep_hidden(cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The kinds that are switched off here, and the way back.
    fn hidden_line(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let names: Vec<&str> =
            Kind::ALL.into_iter().filter(|kind| self.hidden.contains(kind)).map(Kind::name).collect();
        if names.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .pt_1()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.))
                        .text_xs()
                        .text_color(p.muted)
                        .child(format!("Hidden in this project: {}", names.join(", "))),
                )
                .child(Button::new("show-hidden").ghost().xsmall().label("Show again").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.hidden.clear();
                        this.keep_hidden(cx);
                    },
                )))
                .into_any_element(),
        )
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let shown: Vec<&Suggestion> =
            self.found.iter().filter(|found| !self.hidden.contains(&found.kind)).take(logic::MOST).collect();
        let nothing = shown.is_empty();
        let body = match self.look {
            Look::NoSession => {
                kit::empty("Open a session, and this page suggests what to say next in it.", p).into_any_element()
            }
            Look::Working => {
                kit::empty("The agent is working. Suggestions come here once it stops.", p).into_any_element()
            }
            Look::Reading => kit::empty("Reading the session", p).into_any_element(),
            Look::Done if nothing => kit::empty(
                "Nothing stands out in the last piece of work. No command is left failing, and nothing was left open that this page knows to look for.",
                p,
            )
            .into_any_element(),
            Look::Done => v_flex()
                .gap_2()
                .children(shown.into_iter().enumerate().map(|(ix, found)| self.card(found, ix == 0, p, cx)))
                .into_any_element(),
        };
        let helpers = (self.look == Look::Done && self.helpers > 0).then(|| {
            let text = match self.helpers {
                1 => "One of its agents still works, so this may change.".to_owned(),
                count => format!("{count} of its agents still work, so this may change."),
            };
            kit::small(text, p)
        });
        kit::page("followups")
            .pt_2()
            .child(kit::small(
                "From what happened since your last prompt. These are fixed rules: no model is asked.",
                p,
            ))
            .children(helpers)
            .child(body)
            .children(self.problem.clone().map(|problem| div().text_sm().text_color(p.coral).child(problem)))
            .children(self.hidden_line(p, cx))
    }
}
