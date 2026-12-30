//! Links to a place: copied to the clipboard, opened from the clipboard, the command line or the system.

use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use banyan_client::link::{Link, in_project, split_arguments};
use banyan_client::{MessageBody, Part, Place, ToolKind};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardItem, Context, Hsla, KeyBinding, SharedString, Subscription, Task, WeakEntity, Window, actions, div,
    px,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::picker::{Picker, Row, Source, ranges};
use super::{Feature, Reach};
use crate::settings::Settings;
use crate::state::{AppState, Signal, Stage, now};
use crate::theme::Palette;
use crate::words;

actions!(banyan_find, [CopyLink, OpenLink]);

pub const FEATURE: Feature = Feature {
    id: "links",
    label: "Links to a place",
    line: "Copy a link to the message, agent and view you are at. Opening one brings you back.",
    keys: |cx| {
        let mac = cfg!(target_os = "macos");
        cx.bind_keys([
            KeyBinding::new(if mac { "cmd-shift-c" } else { "ctrl-shift-c" }, CopyLink, None),
            KeyBinding::new(if mac { "cmd-shift-l" } else { "ctrl-shift-l" }, OpenLink, None),
        ])
    },
    make: |reach, window, cx| cx.new(|cx| Links::new(reach, window, cx)).into(),
    listen: |root, view| {
        let Ok(links) = view.clone().downcast::<Links>() else { return root };
        let opener = links.clone();
        root.on_action(move |_: &CopyLink, window, cx| {
            // The same keys copy text in a terminal.
            if in_terminal(window) {
                return cx.propagate();
            }
            links.update(cx, |links, cx| links.copy(window, cx));
        })
        .on_action(move |_: &OpenLink, _, cx| opener.update(cx, |links, cx| links.paste(cx)))
    },
};

const SHOWN: Duration = Duration::from_secs(5);
/// The most steps the list of steps holds, newest first.
const STEPS: usize = 2000;

/// Links from outside wait here until the window is there to open them.
static ARRIVED: LazyLock<(Sender<String>, Receiver<String>)> = LazyLock::new(|| async_channel::bounded(4));

/// A link from outside that could not be read, so the shell can say so once even while this
/// feature is off and its layer was never made.
static JUNK: LazyLock<Mutex<bool>> = LazyLock::new(|| Mutex::new(false));

pub fn junk_pending() -> bool {
    std::mem::take(&mut *JUNK.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// Keeps a link from the command line for later and returns the other arguments.
pub fn take(arguments: Vec<String>) -> Vec<String> {
    let (link, rest) = split_arguments(arguments);
    receive(link.into_iter().collect());
    rest
}

pub fn receive(links: Vec<String>) {
    for link in links {
        if Link::read(&link).is_err() {
            *JUNK.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        } else {
            ARRIVED.0.try_send(link).ok();
        }
    }
}

fn in_terminal(window: &Window) -> bool {
    window
        .context_stack()
        .iter()
        .filter_map(|context| context.primary())
        .any(|entry| entry.key.to_ascii_lowercase().contains("terminal"))
}

struct Note {
    text: SharedString,
    detail: SharedString,
    /// Whether it tells of a copied link, which can be made more exact.
    copied: bool,
}

pub struct Links {
    reach: Reach,
    note: Option<Note>,
    /// Closes the card. A new card replaces it, so there is only ever one.
    closing: Option<Task<()>>,
    /// Opened before the service was there.
    waiting: Option<Link>,
    _arrivals: Task<()>,
    _subscription: Subscription,
}

impl Links {
    fn new(reach: Reach, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&reach.state, |this: &mut Self, _, signal, cx| {
            if matches!(signal, Signal::Connection)
                && this.is_connected(cx)
                && let Some(link) = this.waiting.take()
            {
                this.note = None;
                this.visit(link, cx);
            }
        });
        let arrivals = cx.spawn_in(window, async move |this, cx| {
            while let Ok(text) = ARRIVED.1.recv().await {
                let opened = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    this.open(&text, cx);
                });
                if opened.is_err() {
                    return;
                }
            }
        });
        Self { reach, note: None, closing: None, waiting: None, _arrivals: arrivals, _subscription: subscription }
    }

    fn is_connected(&self, cx: &App) -> bool {
        let state = self.reach.state.read(cx);
        state.demo.is_some() || state.api.is_some()
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Pressing the keys again asks for something more exact than what is on screen.
        if self.note.as_ref().is_some_and(|note| note.copied) && self.can_pick(cx) {
            return self.pick(window, cx);
        }
        let place = self.reach.here(cx);
        self.put(place, None, cx);
    }

    /// Puts a link on the clipboard and says in words where it leads.
    fn put(&mut self, place: Place, step: Option<String>, cx: &mut Context<Self>) {
        let state = self.reach.state.read(cx);
        let what = describe(&place, step, state);
        let lead = place.session.as_ref().and_then(|id| state.store.root_of(id)).map(|root| root.info.id.clone());
        let Some(text) = (Link { place, lead }).write() else {
            return self.complain("There is no place here to link to.", cx);
        };
        let detail = text.clone().into();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show(Note { text: format!("Link copied: {what}").into(), detail, copied: true }, cx);
        self.close_later(cx);
    }

    fn show(&mut self, note: Note, cx: &mut Context<Self>) {
        self.closing = None;
        self.note = Some(note);
        cx.notify();
    }

    fn close_later(&mut self, cx: &mut Context<Self>) {
        self.closing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOWN).await;
            this.update(cx, |this, cx| {
                this.note = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn complain(&self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.reach.state.update(cx, |state, cx| state.notice(text, cx));
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        self.open(&text, cx);
    }

    fn open(&mut self, text: &str, cx: &mut Context<Self>) {
        let link = match Link::read(text) {
            Ok(link) => link,
            Err(broken) => return self.complain(broken.to_string(), cx),
        };
        if self.is_connected(cx) {
            return self.visit(link, cx);
        }
        self.waiting = Some(link);
        let note = Note {
            text: "The link opens as soon as BanyanCode is connected".into(),
            detail: SharedString::default(),
            copied: false,
        };
        self.show(note, cx);
    }

    fn visit(&mut self, link: Link, cx: &mut Context<Self>) {
        let Link { mut place, lead } = link;
        place.at = place.at.filter(|at| *at < now());
        let reach = self.reach.clone();
        cx.notify();
        // Without its lead a subagent would open as a session of its own.
        let missing = lead.filter(|id| reach.state.read(cx).store.session(id).is_none());
        let Some(lead) = missing else { return cx.defer(move |cx| reach.go(place, cx)) };
        self.reach.state.update(cx, |state, cx| {
            state.call_then(
                "open that session",
                cx,
                |api| api.session(&lead),
                move |state, info, cx| {
                    state.store.put_session(info);
                    cx.defer(move |cx| reach.go(place, cx));
                },
            )
        });
    }

    fn can_pick(&self, cx: &App) -> bool {
        let state = self.reach.state.read(cx);
        state.shown().and_then(|id| state.store.transcript(id)).is_some_and(|known| !known.messages.is_empty())
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note = None;
        self.closing = None;
        cx.notify();
        let steps = steps(self.reach.state.read(cx), Palette::of(cx));
        let source =
            Steps { links: cx.weak_entity(), steps, shown: Vec::new(), matcher: Matcher::new(Config::DEFAULT) };
        window.defer(cx, move |window, cx| {
            Picker::open(source, "", window, cx);
        });
    }
}

/// "message in Add passkey sign-in, 12m 05s ago".
fn describe(place: &Place, step: Option<String>, state: &AppState) -> String {
    let title = place.session.as_ref().map(|id| {
        let title = state.store.session(id).and_then(|session| session.info.title.clone());
        title.filter(|title| !title.is_empty()).unwrap_or_else(|| "an untitled session".to_owned())
    });
    let view = place
        .view
        .as_deref()
        .and_then(super::view_of)
        .and_then(|view| Stage::ALL.iter().find(|(stage, _)| *stage == view))
        .map(|(_, label)| label.to_lowercase());
    let file = place.file.as_deref().map(words::file_name);
    let what = step.or(file).or_else(|| place.message.is_some().then(|| "message".to_owned()));
    let mut text = match (what, title) {
        (Some(what), Some(title)) => format!("{what} in {title}"),
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => format!("the {} view", view.unwrap_or_default()),
    };
    if let Some(at) = place.at {
        text.push_str(&format!(", {} ago", words::duration(now() - at)));
    }
    text
}

impl Render for Links {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(note) = &self.note else { return div().into_any_element() };
        let p = Palette::of(cx);
        let settings = Settings::get(cx);
        let agents = self.reach.state.read(cx).family().len();
        let left = if settings.show_sessions { 250. } else { 0. } + 12.;
        let bottom = crate::shell::timeline_height(settings, agents) + 12.;
        // Stays over the stage: the chat may hold a question that must not be covered.
        let chat = if settings.show_chat { settings.chat_width } else { 0. };
        let room = window.viewport_size().width - px(left + 12. + chat);
        h_flex()
            .id("link-note")
            .occlude()
            .absolute()
            .left(px(left))
            .bottom(px(bottom))
            .max_w(room.clamp(px(256.), px(560.)))
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .pl_3()
            .pr_2()
            .py_2()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .child(div().size(px(8.)).flex_none().rounded_full().bg(if note.copied { p.moss } else { p.amber }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(190.))
                    .child(div().truncate().text_sm().child(note.text.clone()))
                    .when(!note.detail.is_empty(), |lines| {
                        lines.child(div().truncate().text_xs().text_color(p.faint).child(note.detail.clone()))
                    }),
            )
            .when(note.copied && self.can_pick(cx), |card| {
                let keys = Kbd::global_binding_for_action(&CopyLink, window);
                card.child(
                    Button::new("link-step")
                        .small()
                        .label("Pick a step")
                        .tooltip(match keys {
                            Some(_) => "Link to one step instead. The same keys again do this too",
                            None => "Link to one step instead",
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
                )
            })
            .child(
                Button::new("link-close")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip(if note.copied { "Close" } else { "Do not open the link" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.note = None;
                        this.closing = None;
                        this.waiting = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}

struct Step {
    place: Place,
    label: SharedString,
    side: SharedString,
    dot: Hsla,
    /// The file the step read or changed, as the project knows it.
    file: Option<String>,
}

/// The messages and tool calls of the shown session, newest first.
fn steps(state: &AppState, p: Palette) -> Vec<Step> {
    let Some(session) = state.shown() else { return Vec::new() };
    let Some(transcript) = state.store.transcript(session) else { return Vec::new() };
    let now = now();
    let side = |at: f64| SharedString::from(format!("{} ago", words::duration(now - at)));
    let mut steps = Vec::new();
    for message in transcript.messages.iter().rev() {
        if steps.len() >= STEPS {
            break;
        }
        let place = || Place::message(session.clone(), message.id.clone());
        let plain = |text: &str, dot| {
            let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
            let label = line
                .trim_start_matches(['#', ' '])
                .replace(['`', '*'], "")
                .chars()
                .take(200)
                .collect::<String>()
                .into();
            Some(Step { place: place(), label, side: side(message.time.created), dot, file: None })
        };
        match &message.body {
            MessageBody::User { text, .. } => steps.extend(plain(text, p.accent)),
            MessageBody::Shell { command, .. } => steps.extend(plain(command, p.bark)),
            MessageBody::Assistant(assistant) => {
                for part in assistant.content.iter().rev() {
                    match part {
                        Part::Text { text } => steps.extend(plain(text, p.faint)),
                        Part::Tool(tool) => {
                            let kind = ToolKind::of(&tool.name);
                            let path = matches!(kind, ToolKind::Read | ToolKind::Edit)
                                .then(|| words::describe(&tool.name, tool.state.input(), false).1);
                            steps.push(Step {
                                place: Place { call: Some(tool.id.clone()), ..place() },
                                label: words::action(tool).into(),
                                side: side(tool.time.created),
                                dot: p.tool(kind),
                                file: path.and_then(|path| in_project(&state.directory, &path)),
                            });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    steps
}

struct Steps {
    links: WeakEntity<Links>,
    steps: Vec<Step>,
    /// The step behind each row.
    shown: Vec<usize>,
    matcher: Matcher,
}

impl Source for Steps {
    fn placeholder(&self) -> SharedString {
        "Link to a message or a step".into()
    }

    fn rows(&mut self, query: &str, _: &mut Window, _: &mut Context<Picker<Self>>) -> Vec<Row> {
        let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
        let mut buffer = Vec::new();
        let mut found: Vec<(u32, usize, Vec<u32>)> = Vec::new();
        for (ix, step) in self.steps.iter().enumerate() {
            let mut picked = Vec::new();
            let text = Utf32Str::new(&step.label, &mut buffer);
            let Some(score) = pattern.indices(text, &mut self.matcher, &mut picked) else { continue };
            found.push((score, ix, picked));
        }
        // A stable sort, so equal matches stay newest first.
        found.sort_by_key(|(score, ..)| std::cmp::Reverse(*score));
        self.shown = found.iter().map(|(_, ix, _)| *ix).collect();
        let row = |(_, ix, picked): &(u32, usize, Vec<u32>)| {
            let step = &self.steps[*ix];
            let whole = step.place.call.is_none().then(|| "Links to the whole message".to_owned());
            let detail = step.file.clone().or(whole).unwrap_or_default();
            Row {
                dot: Some(step.dot),
                marks: ranges(&step.label, picked),
                label: step.label.clone(),
                detail: detail.into(),
                side: step.side.clone(),
                ..Row::default()
            }
        };
        found.iter().map(row).collect()
    }

    fn pick(&mut self, ix: usize, second: bool, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(step) = self.shown.get(ix).and_then(|ix| self.steps.get(*ix)) else { return };
        let (place, name) = match step.file.clone().filter(|_| second) {
            Some(file) => (Place { session: step.place.session.clone(), ..Place::file(file) }, None),
            None => (step.place.clone(), Some(format!("\u{201c}{}\u{201d}", step.label))),
        };
        self.links.update(cx, |links, cx| links.put(place, name, cx)).ok();
    }

    fn hint(&self, _: &App) -> SharedString {
        let key = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
        format!("Enter copies a link to the step, {key} Enter a link to its file on the code map").into()
    }
}
