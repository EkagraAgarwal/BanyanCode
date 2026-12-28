//! Follows one session for the small window, and opens, finds and closes that window.

use std::time::Duration;

use banyan_client::api::SessionQuery;
use banyan_client::lab::pip::{self, Glance, News};
use banyan_client::{Change, Id, MessageBody, Part, PermissionReply, PermissionRequest, ToolState};
use gpui_kit::component::TitleBar;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, Bounds, Context, Entity, Pixels, SharedString, Subscription, TitlebarOptions, Window,
    WindowBounds, WindowDecorations, WindowKind, WindowOptions, point, px, size,
};

use super::face::Face;
use crate::state::{AppState, Signal};
use crate::words;

pub const WIDTH: f32 = 260.0;
pub const HEIGHT: f32 = 300.0;
pub const LEAST: (f32, f32) = (220.0, 230.0);
/// Messages fetched for a session the main window has not opened.
const PAGE: u32 = 80;
/// Only these systems have a window kind that stays above other apps. Elsewhere the window manager decides.
pub const STAYS_ON_TOP: bool = cfg!(any(target_os = "windows", target_os = "macos"));

enum Place {
    Shut,
    Opening,
    Open(AnyWindowHandle),
}

pub struct Watch {
    pub state: Entity<AppState>,
    main: AnyWindowHandle,
    /// Shows whichever session needs the user most instead of the open one.
    pub neediest: bool,
    pub hides: bool,
    pub glance: Glance,
    pub family: Vec<Id>,
    pub news: News,
    /// Why the last answer did not arrive.
    pub trouble: Option<SharedString>,
    /// The request whose answer is on its way.
    pub answering: Option<String>,
    /// What the agents do now, or what the pointed one does.
    pub doing: SharedString,
    pointed: Option<Id>,
    /// Tool calls of the last changed message, so streaming text does not redraw the tree.
    seen: (Id, usize, usize),
    asked: Vec<Id>,
    wanted: bool,
    place: Place,
    pub spot: Option<Bounds<Pixels>>,
    _subscriptions: Vec<Subscription>,
}

impl Watch {
    pub fn new(state: Entity<AppState>, window: &Window, cx: &mut Context<Self>) -> Self {
        let weak = cx.weak_entity();
        let subscriptions = vec![
            cx.subscribe(&state, |watch, _, signal, cx| watch.hear(signal, cx)),
            cx.on_window_closed(move |cx, id| {
                weak.update(cx, |watch, cx| {
                    if matches!(&watch.place, Place::Open(open) if open.window_id() == id) {
                        watch.place = Place::Shut;
                        watch.wanted = false;
                        cx.notify();
                    }
                })
                .ok();
            }),
        ];
        let mut watch = Self {
            state,
            main: window.window_handle(),
            neediest: false,
            hides: false,
            glance: Glance::default(),
            family: Vec::new(),
            news: News::default(),
            trouble: None,
            answering: None,
            doing: SharedString::default(),
            pointed: None,
            seen: (Id::from(""), 0, 0),
            asked: Vec::new(),
            wanted: false,
            place: Place::Shut,
            spot: None,
            _subscriptions: subscriptions,
        };
        watch.refresh(cx);
        watch
    }

    fn hear(&mut self, signal: &Signal, cx: &mut Context<Self>) {
        match signal {
            Signal::Store(Change::Permissions | Change::Forms) => {
                self.answering = None;
                self.trouble = None;
                self.refresh(cx);
            }
            Signal::Active | Signal::Connection | Signal::Store(Change::Sessions | Change::Session(_)) => {
                self.refresh(cx);
            }
            Signal::Store(Change::Transcript(id)) if self.family.contains(id) => self.refresh(cx),
            Signal::Store(Change::Message { session, message }) if self.family.contains(session) => {
                let state = self.state.read(cx);
                let known = state.store.transcript(session).and_then(|known| known.get(message));
                let Some(MessageBody::Assistant(assistant)) = known.map(|message| &message.body) else { return };
                let tools = || assistant.content.iter().filter(|part| matches!(part, Part::Tool(_)));
                let settled = |part: &&Part| matches!(part, Part::Tool(tool) if !matches!(tool.state, ToolState::Streaming { .. }) && !tool.state.is_live());
                let seen = (message.clone(), tools().count(), tools().filter(settled).count());
                if seen != self.seen {
                    self.seen = seen;
                    self.refresh(cx);
                }
            }
            Signal::Notice(text) if self.answering.take().is_some() => {
                self.trouble = Some(text.clone());
                cx.notify();
            }
            _ => {}
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let root =
            if self.neediest { pip::neediest(&state.store, self.glance.root.as_ref()) } else { state.active.clone() };
        self.glance = Glance::of(&state.store, root.as_ref());
        self.family = root.as_ref().map(|root| pip::family(&state.store, root)).unwrap_or_default();
        self.news.update(&state.store);
        let show = self.wanted && (!self.hides || pip::busy(&state.store) || !self.news.lines.is_empty());
        self.describe(cx);
        if let Some(root) = root {
            self.fetch(root, cx);
        }
        match &self.place {
            Place::Shut if show => self.open(cx),
            Place::Open(_) if !show => self.shut(cx),
            _ => {}
        }
        cx.notify();
    }

    /// The last thing an agent of the family did, or the pointed agent did.
    fn describe(&mut self, cx: &Context<Self>) {
        let state = self.state.read(cx);
        let store = &state.store;
        let shown = |id: &&Id| match &self.pointed {
            Some(pointed) => pointed == *id,
            None => store.session(id).is_some_and(|session| session.run.is_live()),
        };
        let last = |id: &Id| {
            store.transcript(id)?.messages.iter().rev().find_map(|message| match &message.body {
                MessageBody::Assistant(assistant) => assistant.content.iter().rev().find_map(|part| match part {
                    Part::Tool(tool) => Some((tool.time.created, words::action(tool))),
                    _ => None,
                }),
                _ => None,
            })
        };
        let doing = self.family.iter().filter(shown).filter_map(last).max_by(|a, b| a.0.total_cmp(&b.0));
        let doing = doing.map(|(_, doing)| doing).unwrap_or_default();
        self.doing = match &self.pointed {
            Some(id) if doing.is_empty() => pip::title(store, id),
            Some(id) => format!("{}: {doing}", pip::title(store, id)),
            None => doing,
        }
        .into();
    }

    pub fn point_at(&mut self, agent: Option<Id>, cx: &mut Context<Self>) {
        if self.pointed != agent {
            self.pointed = agent;
            self.describe(cx);
            cx.notify();
        }
    }

    /// Loads the steps of a session that was never opened. The open one loads by itself.
    fn fetch(&mut self, root: Id, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.api.is_none() || state.active.as_ref() == Some(&root) || self.asked.contains(&root) {
            return;
        }
        self.asked.push(root.clone());
        self.state.update(cx, |state, cx| {
            load(state, root.clone(), cx);
            let query = SessionQuery { parent: Some(Some(root.to_string())), limit: 100, ..Default::default() };
            state.call_then(
                "load its agents",
                cx,
                |api| api.sessions(query),
                |state, page, cx| {
                    let children: Vec<Id> = page.items.iter().map(|info| info.id.clone()).collect();
                    let change = state.store.set_sessions(page.items);
                    children.into_iter().for_each(|child| load(state, child, cx));
                    cx.emit(Signal::Store(change));
                },
            );
        });
    }

    pub fn follow(&mut self, neediest: bool, cx: &mut Context<Self>) {
        self.neediest = neediest;
        self.refresh(cx);
    }

    pub fn hide(&mut self, hides: bool, cx: &mut Context<Self>) {
        self.hides = hides;
        self.refresh(cx);
    }

    pub fn seen(&mut self, session: &Id, cx: &mut Context<Self>) {
        self.news.seen(session);
        self.refresh(cx);
    }

    pub fn answer(&mut self, ask: &PermissionRequest, reply: PermissionReply, cx: &mut Context<Self>) {
        self.answering = Some(ask.id.clone());
        self.trouble = None;
        let (session, id) = (ask.session.clone(), ask.id.clone());
        self.state.update(cx, |state, cx| {
            state.call("answer the request", cx, |api| api.reply_permission(&session, &id, reply, None));
        });
        cx.notify();
    }

    /// Brings the main window to the front, with this session or agent open.
    pub fn open_in_main(&mut self, session: Option<Id>, cx: &mut Context<Self>) {
        if let Some(session) = session {
            self.news.seen(&session);
            self.state.update(cx, |state, cx| state.open(session, cx));
        }
        let main = self.main;
        cx.defer(move |cx| {
            main.update(cx, |_, window, _| window.activate_window()).ok();
        });
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.place, Place::Shut)
    }

    /// The user switched the window on but nothing runs, so it waits out of sight.
    pub fn is_waiting(&self) -> bool {
        self.wanted && !self.is_open()
    }

    /// Opens the small window, or brings the one there is to the front.
    pub fn show(&mut self, main: &Window, cx: &mut Context<Self>) {
        self.wanted = true;
        match self.place {
            Place::Open(window) => {
                cx.defer(move |cx| {
                    window.update(cx, |_, window, _| window.activate_window()).ok();
                });
            }
            Place::Opening => {}
            Place::Shut => {
                if self.spot.is_none() {
                    self.spot = main.display(cx).map(|display| {
                        let room = display.visible_bounds();
                        let corner = room.bottom_right() - point(px(WIDTH + 24.0), px(HEIGHT + 24.0));
                        Bounds::new(corner, size(px(WIDTH), px(HEIGHT)))
                    });
                }
                self.open(cx);
            }
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.wanted = false;
        self.shut(cx);
        cx.notify();
    }

    fn shut(&mut self, cx: &mut gpui_kit::App) {
        if let Place::Open(window) = std::mem::replace(&mut self.place, Place::Shut) {
            cx.defer(move |cx| {
                window.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
    }

    /// For when the view goes away, which leaves nobody to manage the window.
    pub fn end(&mut self, cx: &mut gpui_kit::App) {
        self.wanted = false;
        self.shut(cx);
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        self.place = Place::Opening;
        let bounds = self.spot.unwrap_or_else(|| Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx));
        let title = Some("BanyanCode small window".into());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: (!STAYS_ON_TOP).then(|| TitlebarOptions { title, ..TitleBar::title_bar_options() }),
            kind: if STAYS_ON_TOP { WindowKind::PopUp } else { WindowKind::Floating },
            focus: false,
            is_minimizable: false,
            is_resizable: !STAYS_ON_TOP,
            window_min_size: Some(size(px(LEAST.0), px(LEAST.1))),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("banyancode-desktop".into()),
            // The tree turns slowly, so a few frames a second look the same and cost less.
            inactive_frame_interval: Some(Duration::from_millis(66)),
            ..Default::default()
        };
        let (watch, main) = (cx.entity(), self.main);
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("BanyanCode small window");
            cx.new(|cx| Face::floating(watch, main, window, cx))
        });
        cx.spawn(async move |this, cx| {
            let opened = opened.await;
            this.update(cx, |watch, cx| {
                match opened {
                    Ok((window, _)) if watch.wanted => watch.place = Place::Open(window),
                    Ok((window, _)) => {
                        watch.place = Place::Open(window);
                        watch.shut(cx);
                    }
                    Err(error) => {
                        watch.place = Place::Shut;
                        watch.wanted = false;
                        watch.trouble = Some(format!("Could not open the small window: {error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

fn load(state: &mut AppState, id: Id, cx: &mut Context<AppState>) {
    if state.store.transcript(&id).is_some_and(|known| known.loaded) {
        return;
    }
    let session = id.clone();
    state.call_then(
        "load the session",
        cx,
        |api| api.messages(&id, PAGE, None),
        move |state, page, cx| {
            let change = state.store.set_messages(&session, page.items, page.older);
            cx.emit(Signal::Store(change));
            cx.notify();
        },
    );
}
