//! A guided tour over the scripted demo, for someone who has never used a coding agent.
//!
//! Every stop sets the app up by itself, so it works whatever the script or the user did before.

use std::time::Duration;

use banyan_client::{Id, MessageBody, Part, Store};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, Global, KeyDownEvent, PathPromptOptions, Pixels, Role,
    Size, Subscription, Window, bounds, div, point, px, size,
};
use serde::{Deserialize, Serialize};

use super::{Command, Piece, host, on, pieces};
use crate::settings::Settings;
use crate::shell::OpenPalette;
use crate::state::{AppState, Source, Stage};
use crate::theme::Palette;

const ID: &str = "tour";

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Take the tour",
        about: "Two minutes over a scripted demo. No model runs and no file changes. You can end it at any time.",
        run: |state, window, cx| start(state, window, cx),
    }],
    keys: Some(recover),
    begin: Some(begin),
    overlay: Some(overlay),
    ..Piece::new(
        ID,
        "Guided tour",
        "Explains the window step by step over the scripted demo. It can also run by itself, for a screen at a stand.",
    )
});

/// What a stop talks about, and so where its outline goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Area {
    Window,
    Stage,
    Chat,
    TitleBar,
}

/// A line that depends on what the demo is doing when the stop shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Extra {
    None,
    Agent,
    Asks,
    Palette,
    Ending,
}

struct Stop {
    title: &'static str,
    text: &'static str,
    stage: Stage,
    chat: bool,
    area: Area,
    extra: Extra,
}

const STOPS: &[Stop] = &[
    Stop {
        title: "You ask, agents work, you check",
        text: "You describe a change in plain words. A lead agent makes a plan and hands parts of it to other agents. \
               They read and edit the files of a project, and this window shows what they do while they do it. What \
               runs now is a script: no model answers and none of your files change.",
        stage: Stage::Grove,
        chat: false,
        area: Area::Window,
        extra: Extra::None,
    },
    Stop {
        title: "The tree is the team",
        text: "The trunk is the lead agent, the one you talk to. Every limb is an agent it started for one part of the \
               work. Coloured blocks are their steps. You see who is busy and who is done without reading a long log.",
        stage: Stage::Grove,
        chat: true,
        area: Area::Stage,
        extra: Extra::None,
    },
    Stop {
        title: "One agent up close",
        text: "Click a limb, and the chat shows that agent alone: what it was asked, what it did and what it answered. \
               Lead, at the top of the chat, takes you back.",
        stage: Stage::Grove,
        chat: true,
        area: Area::Chat,
        extra: Extra::Agent,
    },
    Stop {
        title: "Every step is written down",
        text: "Between the words are the steps: files read, commands run, edits made. Open one to see the details. You \
               do not have to believe an agent when it says that something works, because you can look.",
        stage: Stage::Grove,
        chat: true,
        area: Area::Chat,
        extra: Extra::None,
    },
    Stop {
        title: "It asks, and you decide",
        text: "When a step needs your permission, the agent stops and asks above the message box. Allow it once, always \
               allow it, or say no and tell it why. It can also ask a question, such as which of two designs to build.",
        stage: Stage::Grove,
        chat: true,
        area: Area::Chat,
        extra: Extra::Asks,
    },
    Stop {
        title: "Where the work happens",
        text: "Each block is a file, on the plate of its folder. A block is taller when more files use it, so a change \
               there can break more. Blocks light up as agents read and edit them.",
        stage: Stage::Map,
        chat: true,
        area: Area::Stage,
        extra: Extra::None,
    },
    Stop {
        title: "Check before you keep it",
        text: "Review shows every change, piece by piece. Keep it, undo it or write a comment. If you take one habit \
               from this tour, take this one: agents can be wrong in ways that look right.",
        stage: Stage::Review,
        chat: true,
        area: Area::Stage,
        extra: Extra::None,
    },
    Stop {
        title: "One box finds everything",
        text: "The magnifier in the title bar opens a search over commands, sessions and files. You do not have to \
               remember where anything is.",
        stage: Stage::Grove,
        chat: true,
        area: Area::TitleBar,
        extra: Extra::Palette,
    },
    Stop {
        title: "Now you",
        text: "Write something in the chat to try it. The demo answers from a script. In a project of your own, begin \
               with something small that you can check yourself, such as having one folder explained or one test fixed.",
        stage: Stage::Grove,
        chat: true,
        area: Area::Window,
        extra: Extra::Ending,
    },
];

/// Where the tour is. Holds no part of the window, so every path through it can be tested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Walk {
    at: usize,
    /// Goes on by itself, and starts over after the last stop.
    auto: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Next,
    Back,
    End,
    Auto(bool),
    /// The reading time of the stop is over.
    Time,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Nothing about the app changes.
    Stay,
    /// Another stop shows.
    Show,
    Over,
    /// From the first stop, on a fresh demo.
    Again,
}

impl Walk {
    fn step(&mut self, input: Input, stops: usize) -> Outcome {
        let last = self.at + 1 >= stops;
        match input {
            Input::End => Outcome::Over,
            Input::Auto(auto) => {
                self.auto = auto;
                Outcome::Stay
            }
            Input::Time if !self.auto => Outcome::Stay,
            Input::Time if last => Outcome::Again,
            Input::Next if last => Outcome::Over,
            Input::Next | Input::Time => {
                self.at += 1;
                Outcome::Show
            }
            Input::Back if self.at == 0 => Outcome::Stay,
            Input::Back => {
                self.at -= 1;
                Outcome::Show
            }
        }
    }
}

/// Long enough to read a text aloud, and to look at what it is about.
fn reading_time(text: &str) -> Duration {
    Duration::from_millis(4_000 + 380 * text.split_whitespace().count() as u64)
}

/// The settings the tour changes, as they were before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Before {
    show_chat: bool,
    show_sessions: bool,
    show_timeline: bool,
}

const SAVED: &str = "tour:saved:";

fn borrow(settings: &mut Settings, chat: bool) {
    if !settings.start_seen.iter().any(|fact| fact.starts_with(SAVED)) {
        let before = Before {
            show_chat: settings.show_chat,
            show_sessions: settings.show_sessions,
            show_timeline: settings.show_timeline,
        };
        let Ok(saved) = serde_json::to_string(&before) else { return };
        settings.start_seen.insert(format!("{SAVED}{saved}"));
        settings.show_sessions = false;
        settings.show_timeline = false;
    }
    settings.show_chat = chat;
}

fn give_back(settings: &mut Settings) {
    let saved = settings.start_seen.iter().find_map(|fact| fact.strip_prefix(SAVED).map(str::to_owned));
    settings.start_seen.retain(|fact| !fact.starts_with(SAVED));
    let Some(before) = saved.and_then(|saved| serde_json::from_str::<Before>(&saved).ok()) else { return };
    settings.show_chat = before.show_chat;
    // A panel that is back already was opened during the tour, so it stays.
    settings.show_sessions |= before.show_sessions;
    settings.show_timeline |= before.show_timeline;
}

/// Where the user came from, to go back there afterwards.
#[derive(Clone, Debug, PartialEq)]
enum Origin {
    Demo(&'static str),
    Project(String),
}

impl Origin {
    fn of(state: &AppState) -> Self {
        match (&state.demo, state.scenario) {
            (Some(_), scenario) => Self::Demo(scenario.map_or(DEMO, |scenario| scenario.id)),
            _ => Self::Project(state.directory.clone()),
        }
    }
}

const DEMO: &str = "passkey";

/// Set while the app reopens on the demo; the tour begins once it is there.
struct Wanted {
    origin: Origin,
    auto: bool,
}

#[derive(Default)]
struct Live {
    wanted: Option<Wanted>,
    card: Option<Entity<Card>>,
}

impl Global for Live {}

fn recover(cx: &mut App) {
    cx.set_global(Live::default());
    // The app closed during a tour, so the panels it hid are still hidden.
    if Settings::get(cx).start_seen.iter().any(|fact| fact.starts_with(SAVED)) {
        Settings::change(cx, give_back);
    }
}

fn start(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let origin = Origin::of(state.read(cx));
    launch(origin, false, window, cx);
}

fn launch(origin: Origin, auto: bool, window: &mut Window, cx: &mut App) {
    cx.global_mut::<Live>().wanted = Some(Wanted { origin, auto });
    host::launch(Source::Demo, window, cx);
}

fn begin(state: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let Some(wanted) = cx.global_mut::<Live>().wanted.take() else {
        // The user opened something else, and the tour has nothing to show there.
        return finish(cx);
    };
    let card = cx.new(|cx| Card::new(state.clone(), wanted, window, cx));
    cx.global_mut::<Live>().card = Some(card.clone());
    card.update(cx, |card, cx| {
        card.show(window, cx);
        card.focus.focus(window, cx);
    });
    host::refresh(cx);
}

/// Takes the card away and puts the panels back.
fn finish(cx: &mut App) {
    if cx.global_mut::<Live>().card.take().is_none() {
        return;
    }
    Settings::change(cx, give_back);
    host::refresh(cx);
}

fn overlay(_: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
    Some(cx.global::<Live>().card.clone()?.into_any_element())
}

struct Card {
    state: Entity<AppState>,
    root: Option<Id>,
    origin: Origin,
    walk: Walk,
    /// Counts the stops shown, so a timer for an earlier one does nothing.
    turn: u64,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Card {
    fn new(state: Entity<AppState>, wanted: Wanted, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe_global::<Settings>(|_, cx| {
                if !on(ID, cx) {
                    cx.defer(finish);
                }
                cx.notify();
            }),
        ];
        Self {
            root: state.read(cx).active.clone(),
            state,
            origin: wanted.origin,
            walk: Walk { at: 0, auto: wanted.auto },
            turn: 0,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn stop(&self) -> &'static Stop {
        &STOPS[self.walk.at.min(STOPS.len() - 1)]
    }

    /// Sets the app up for the current stop.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stop = self.stop();
        Settings::change(cx, |settings| borrow(settings, stop.chat));
        let root = self.root.clone();
        self.state.update(cx, |state, cx| {
            if let Some(root) = root.filter(|root| state.active.as_ref() != Some(root)) {
                state.open(root, cx);
            }
            state.seek(None, cx);
            let agent = (stop.extra == Extra::Agent).then(|| busiest(&state.store, state.active.as_ref()?)).flatten();
            state.focus_on(agent, cx);
            state.show(stop.stage, cx);
        });
        self.wait(window, cx);
        cx.notify();
    }

    /// Goes on by itself after a while, when that is switched on.
    fn wait(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.turn += 1;
        if !self.walk.auto {
            return;
        }
        let (turn, time) = (self.turn, reading_time(self.stop().text));
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(time).await;
            this.update_in(cx, |this, window, cx| {
                if this.turn != turn {
                    return;
                }
                // Someone is using a menu or a window over the app, so the tour waits for them.
                if gpui_kit::component::WindowExt::has_active_dialog(window, cx) {
                    return this.wait(window, cx);
                }
                this.input(Input::Time, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn input(&mut self, input: Input, window: &mut Window, cx: &mut Context<Self>) {
        match self.walk.step(input, STOPS.len()) {
            Outcome::Show => self.show(window, cx),
            Outcome::Over => self.leave(window, cx),
            Outcome::Again => {
                let origin = self.origin.clone();
                window.defer(cx, move |window, cx| launch(origin, true, window, cx));
            }
            Outcome::Stay => {
                self.wait(window, cx);
                cx.notify();
            }
        }
    }

    /// Ends the tour and goes back to where the user came from.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = match &self.origin {
            Origin::Demo(DEMO) => None,
            Origin::Demo(id) => Some(Source::Scenario { id: (*id).to_owned(), hold: false }),
            Origin::Project(directory) => Some(Source::Service { directory: Some(directory.clone()) }),
        };
        window.defer(cx, move |window, cx| {
            finish(cx);
            if let Some(source) = source {
                host::launch(source, window, cx);
            }
        });
    }

    fn open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else { return };
                    window.defer(cx, move |window, cx| {
                        finish(cx);
                        host::launch(Source::Service { directory: Some(path.display().to_string()) }, window, cx);
                    });
                }
                Ok(Ok(None)) => {}
                _ => this.state.update(cx, |state, cx| {
                    state.notice("The system could not show a window to choose a folder. Start the app with the folder's path instead.", cx)
                }),
            })
            .ok();
        })
        .detach();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let input = match event.keystroke.key.as_str() {
            "right" => Input::Next,
            "left" => Input::Back,
            "escape" => Input::End,
            _ => return,
        };
        // Next would end the tour on the last stop, and an arrow key should not do that by surprise.
        if input == Input::Next && self.walk.at + 1 >= STOPS.len() {
            return;
        }
        cx.stop_propagation();
        self.input(input, window, cx);
    }

    fn extra(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = |text: String| div().text_sm().text_color(p.muted).child(text);
        let state = self.state.read(cx);
        match self.stop().extra {
            Extra::None => None,
            Extra::Agent => {
                let title = state.focus.as_ref().and_then(|id| state.store.session(id)?.info.title.clone())?;
                Some(note(format!("Open now: {title}")).into_any_element())
            }
            Extra::Asks => {
                let waiting = !state.store.permissions.is_empty() || !state.store.forms.is_empty();
                let text = if waiting {
                    "One is waiting in the chat now. The script answers it by itself in a moment."
                } else {
                    "The script asks one permission and one question, and answers both by itself. None is waiting now."
                };
                Some(note(text.into()).into_any_element())
            }
            Extra::Palette => Some(
                h_flex()
                    .gap_2()
                    .child(Button::new("tour-palette").small().label("Open it").on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(OpenPalette), cx);
                    }))
                    .children(Kbd::global_binding_for_action(&OpenPalette, window))
                    .into_any_element(),
            ),
            Extra::Ending => Some(self.ending(p, cx).into_any_element()),
        }
    }

    fn ending(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let practice = pieces()
            .find(|piece| piece.id == "practice" && on(piece.id, cx))
            .and_then(|piece| piece.commands.first());
        let own = match &self.origin {
            Origin::Project(_) => Button::new("tour-back").label("Go back to my project").on_click(
                cx.listener(|this, _, window, cx| this.leave(window, cx)),
            ),
            Origin::Demo(_) => Button::new("tour-open")
                .label("Open a project folder")
                .on_click(cx.listener(|this, _, window, cx| this.open_folder(window, cx))),
        };
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("A project of your own uses the BanyanCode service on this computer and a model you choose."),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(practice.map(|command| {
                        let (state, run) = (self.state.clone(), command.run);
                        Button::new("tour-practice").small().label(command.label).on_click(move |_, window, cx| {
                            finish(cx);
                            run(&state, window, cx);
                        })
                    }))
                    .child(own.small())
                    .child(
                        Button::new("tour-stay")
                            .small()
                            .label("Stay in the demo")
                            .on_click(|_, _, cx| cx.defer(finish)),
                    ),
            )
    }

    /// Whether the app still shows what the stop talks about.
    fn in_place(&self, cx: &App) -> bool {
        let (stop, state) = (self.stop(), self.state.read(cx));
        state.stage == stop.stage && state.active == self.root && Settings::get(cx).show_chat == stop.chat
    }

    fn card(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let stop = self.stop();
        let last = self.walk.at + 1 == STOPS.len();
        let extra = self.extra(p, window, cx);
        let in_place = self.in_place(cx);
        v_flex()
            .id("tour-card")
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::Group)
            .aria_label(format!("Tour, {} of {}: {}", self.walk.at + 1, STOPS.len(), stop.title))
            .on_key_down(cx.listener(Self::key))
            .occlude()
            .w_full()
            .p_4()
            .gap_3()
            .rounded(px(10.))
            .border_1()
            .border_color(p.line_strong)
            .focus_visible(|card| card.border_color(p.lime))
            .bg(p.raised)
            .text_color(p.text)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(div().flex_1().min_w_0().font_semibold().child(stop.title))
                    .child(div().flex_none().text_sm().text_color(p.muted).child(format!(
                        "{} of {}",
                        self.walk.at + 1,
                        STOPS.len()
                    ))),
            )
            .child(div().text_sm().child(stop.text))
            .children(extra)
            .when(!in_place, |card| {
                card.child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().text_sm().text_color(p.muted).child("You went somewhere else."))
                        .child(
                            Button::new("tour-return")
                                .small()
                                .label("Show this stop")
                                .on_click(cx.listener(|this, _, window, cx| this.show(window, cx))),
                        ),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("tour-end")
                            .ghost()
                            .small()
                            .label("End")
                            .tooltip(match self.origin {
                                Origin::Project(_) => "End the tour and go back to your project",
                                Origin::Demo(_) => "End the tour",
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.input(Input::End, window, cx))),
                    )
                    .child(div().flex_1())
                    .when(self.walk.at > 0, |row| {
                        row.child(
                            Button::new("tour-previous")
                                .small()
                                .label("Back")
                                .on_click(cx.listener(|this, _, window, cx| this.input(Input::Back, window, cx))),
                        )
                    })
                    .when(!last, |row| {
                        row.child(
                            Button::new("tour-next")
                                .primary()
                                .small()
                                .label("Next")
                                .on_click(cx.listener(|this, _, window, cx| this.input(Input::Next, window, cx))),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(p.line)
                    .child(
                        Switch::new("tour-auto")
                            .small()
                            .checked(self.walk.auto)
                            .accessibility_label("Go on by itself")
                            .on_click(cx.listener(|this, on: &bool, window, cx| {
                                this.input(Input::Auto(*on), window, cx);
                            })),
                    )
                    .child(div().text_sm().text_color(p.muted).child("Go on by itself, and start over at the end")),
            )
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let settings = Settings::get(cx);
        let view = window.viewport_size();
        let chat = settings.show_chat.then(|| chat_width(view.width.into(), settings));
        let area = self.stop().area;
        let outline = self.in_place(cx).then(|| outline(area, view, settings)).flatten();
        let place = place(area, view, chat);
        div()
            .absolute()
            .inset_0()
            .children(outline.map(|outline| {
                div()
                    .absolute()
                    .left(outline.origin.x)
                    .top(outline.origin.y)
                    .w(outline.size.width)
                    .h(outline.size.height)
                    .rounded(px(8.))
                    .border_2()
                    .border_color(p.lime)
            }))
            .child(
                div()
                    .absolute()
                    .right(px(place.right))
                    .w(px(place.width))
                    .map(|card| if place.top { card.top(px(BAR + GAP)) } else { card.bottom(px(GAP)) })
                    .child(self.card(p, window, cx)),
            )
    }
}

const BAR: f32 = 44.0;
const TABS: f32 = 48.0;
const SESSIONS: f32 = 250.0;
const GAP: f32 = 16.0;
/// The narrowest the stage and the chat get, see `shell.rs`.
const LEAST_STAGE: f32 = 280.0;
const LEAST_CHAT: f32 = 320.0;

/// The width the shell gives the chat in a window this wide.
fn chat_width(window: f32, settings: &Settings) -> f32 {
    let sessions = if settings.show_sessions { SESSIONS } else { 0.0 };
    settings.chat_width.min(window - sessions - LEAST_STAGE).max(LEAST_CHAT)
}

/// Follows the edges of the area a stop talks about.
fn outline(area: Area, view: Size<Pixels>, settings: &Settings) -> Option<Bounds<Pixels>> {
    let (width, height): (f32, f32) = (view.width.into(), view.height.into());
    let chat = if settings.show_chat { chat_width(width, settings) } else { 0.0 };
    let left = if settings.show_sessions { SESSIONS } else { 0.0 };
    let (x, y, right, bottom) = match area {
        Area::Window => return None,
        Area::Stage => (left, BAR + TABS, width - chat, height),
        Area::Chat => (width - chat, BAR, width, height),
        Area::TitleBar => (0.0, 0.0, width, BAR),
    };
    let inset = if area == Area::TitleBar { 2.0 } else { 4.0 };
    Some(bounds(
        point(px(x + inset), px(y + inset)),
        size(px(right - x - inset * 2.0), px(bottom - y - inset * 2.0)),
    ))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    right: f32,
    width: f32,
    /// Under the title bar instead of at the bottom.
    top: bool,
}

/// Beside the area, so the card never covers what it talks about.
fn place(area: Area, view: Size<Pixels>, chat: Option<f32>) -> Place {
    const WIDTH: f32 = 380.0;
    let window: f32 = view.width.into();
    let beside_chat = area == Area::Chat;
    let room = match chat {
        Some(chat) if beside_chat => window - chat,
        Some(chat) => chat,
        None => window,
    };
    Place {
        right: GAP + chat.filter(|_| beside_chat).unwrap_or_default(),
        width: WIDTH.min(room - GAP * 2.0),
        top: area == Area::TitleBar,
    }
}

/// The subagent with the most steps, which has the most to look at.
fn busiest(store: &Store, root: &Id) -> Option<Id> {
    let steps = |id: &Id| {
        let messages = store.transcript(id).map(|transcript| transcript.messages.as_slice()).unwrap_or_default();
        messages
            .iter()
            .filter_map(|message| match &message.body {
                MessageBody::Assistant(assistant) => Some(&assistant.content),
                _ => None,
            })
            .flatten()
            .filter(|part| matches!(part, Part::Tool(_)))
            .count()
    };
    store.children(root).into_iter().map(|child| child.info.id.clone()).max_by_key(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(width: f32, height: f32) -> Size<Pixels> {
        size(px(width), px(height))
    }

    #[test]
    fn walks_from_the_first_stop_to_the_last_and_ends() {
        let mut walk = Walk::default();
        assert_eq!(walk.step(Input::Back, 3), Outcome::Stay);
        assert_eq!(walk.step(Input::Next, 3), Outcome::Show);
        assert_eq!(walk.step(Input::Next, 3), Outcome::Show);
        assert_eq!(walk.at, 2);
        assert_eq!(walk.step(Input::Back, 3), Outcome::Show);
        assert_eq!(walk.step(Input::Next, 3), Outcome::Show);
        assert_eq!(walk.step(Input::Next, 3), Outcome::Over);
        assert_eq!(walk.at, 2);
    }

    #[test]
    fn time_only_counts_when_it_goes_on_by_itself() {
        let mut walk = Walk::default();
        assert_eq!(walk.step(Input::Time, 2), Outcome::Stay);
        assert_eq!(walk.step(Input::Auto(true), 2), Outcome::Stay);
        assert_eq!(walk.step(Input::Time, 2), Outcome::Show);
        assert_eq!(walk.step(Input::Time, 2), Outcome::Again);
        assert_eq!(walk.step(Input::Auto(false), 2), Outcome::Stay);
        assert_eq!(walk.step(Input::Time, 2), Outcome::Stay);
        assert_eq!(walk.step(Input::End, 2), Outcome::Over);
    }

    #[test]
    fn the_whole_tour_takes_a_few_minutes_at_most() {
        let total: u64 = STOPS.iter().map(|stop| reading_time(stop.text).as_secs()).sum();
        assert!((90..=240).contains(&total), "{total} seconds");
        assert!((7..=9).contains(&STOPS.len()));
    }

    #[test]
    fn puts_the_panels_back() {
        let before = Settings { show_chat: false, show_sessions: true, show_timeline: false, ..Settings::default() };
        let mut settings = before.clone();
        borrow(&mut settings, true);
        borrow(&mut settings, false);
        borrow(&mut settings, true);
        assert!(settings.show_chat && !settings.show_sessions && !settings.show_timeline);
        let mut reopened = Settings::parse(&serde_json::to_string(&settings).unwrap(), false);
        give_back(&mut settings);
        give_back(&mut reopened);
        assert_eq!(settings, before);
        assert_eq!(reopened, before);
    }

    #[test]
    fn a_panel_opened_during_the_tour_stays_open() {
        let mut settings = Settings { show_sessions: false, ..Settings::default() };
        borrow(&mut settings, true);
        settings.show_sessions = true;
        give_back(&mut settings);
        assert!(settings.show_sessions);
    }

    #[test]
    fn the_card_stays_off_the_area_it_talks_about() {
        let settings = Settings { show_sessions: false, ..Settings::default() };
        for (width, height) in [(1440.0, 900.0), (900.0, 600.0), (760.0, 520.0)] {
            let view = view(width, height);
            let chat = chat_width(width, &settings);
            for area in [Area::Stage, Area::Chat] {
                let card = place(area, view, Some(chat));
                let outline = outline(area, view, &settings).unwrap();
                let (left, right) = (px(width - card.right - card.width), px(width - card.right));
                assert!(card.width >= 280.0, "{width}: {card:?}");
                assert!(left >= px(0.));
                assert!(left >= outline.right() || right <= outline.left(), "{width}: {area:?}");
            }
        }
    }

    #[test]
    fn picks_the_agent_with_the_most_steps() {
        let seed = banyan_client::demo::seed(0.0);
        let mut store = Store::default();
        store.set_sessions(seed.sessions);
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        let agent = busiest(&store, &seed.active).unwrap();
        assert!(store.session(&agent).unwrap().info.parent.as_deref() == Some(&*seed.active));
        assert_eq!(busiest(&store, &"nobody".into()), None);
    }
}
