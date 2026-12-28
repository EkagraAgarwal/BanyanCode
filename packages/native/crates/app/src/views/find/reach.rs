//! Going to a place, and knowing the place the user is at.

use std::time::Duration;

use banyan_client::Place;
use gpui_kit::{App, AsyncApp, Entity};

use crate::settings::Settings;
use crate::state::{AppState, Stage};
use crate::views::{chat::Chat, map::CodeMap};

/// How long to wait for a page of messages or for the code map before giving up.
const TRIES: usize = 80;
const PAUSE: Duration = Duration::from_millis(150);

const VIEWS: [(Stage, &str); 5] = [
    (Stage::Grove, "grove"),
    (Stage::Map, "map"),
    (Stage::Fleet, "agents"),
    (Stage::Review, "review"),
    (Stage::Terminal, "terminal"),
];

pub fn view_name(stage: Stage) -> &'static str {
    VIEWS.iter().find(|(known, _)| *known == stage).map_or("grove", |(_, name)| name)
}

pub fn view_of(name: &str) -> Option<Stage> {
    VIEWS.iter().find(|(_, known)| *known == name).map(|(stage, _)| *stage)
}

/// What a feature needs to take the user somewhere.
#[derive(Clone)]
pub struct Reach {
    pub state: Entity<AppState>,
    pub chat: Entity<Chat>,
    map: Entity<CodeMap>,
}

enum Step {
    Done,
    Wait,
    Gone(&'static str),
}

impl Reach {
    pub fn new(state: Entity<AppState>, chat: Entity<Chat>, map: Entity<CodeMap>) -> Self {
        Self { state, chat, map }
    }

    /// Where the user is now: the session, the message being read, the view and the moment.
    pub fn here(&self, cx: &App) -> Place {
        let state = self.state.read(cx);
        Place {
            session: state.shown().cloned(),
            message: self.chat.read(cx).reading(cx),
            at: state.playhead,
            view: Some(view_name(state.stage).to_owned()),
            ..Place::default()
        }
    }

    /// Opens a place. Messages that are not loaded yet are fetched first.
    pub fn go(&self, place: Place, cx: &mut App) {
        let known = place.session.as_ref().is_none_or(|id| self.state.read(cx).store.session(id).is_some());
        if known {
            return self.enter(place, cx);
        }
        let Some(id) = place.session.clone() else { return };
        let reach = self.clone();
        self.state.update(cx, |state, cx| {
            state.call_then(
                "open that session",
                cx,
                |api| api.session(&id),
                move |state, info, cx| {
                    state.store.put_session(info);
                    cx.defer(move |cx| reach.enter(place, cx));
                },
            )
        });
    }

    fn enter(&self, place: Place, cx: &mut App) {
        self.state.update(cx, |state, cx| {
            if let Some(id) = &place.session
                && state.shown() != Some(id)
            {
                state.open(id.clone(), cx);
                let focus = state.focus.take();
                state.focus_on(focus, cx);
            }
            if let Some(stage) = place.view.as_deref().and_then(view_of) {
                state.show(stage, cx);
            }
            if place.session.is_some() {
                state.seek(place.at, cx);
            }
        });
        if place.message.is_some() {
            Settings::change(cx, |s| s.show_chat = true);
        }
        if place.message.is_none() && place.file.is_none() {
            return;
        }
        let reach = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            for _ in 0..TRIES {
                match cx.update(|cx| reach.step(&place, cx)) {
                    Step::Done => return,
                    Step::Wait => cx.background_executor().timer(PAUSE).await,
                    Step::Gone(why) => {
                        return cx.update(|cx| reach.state.update(cx, |state, cx| state.notice(why, cx)));
                    }
                }
            }
        })
        .detach();
    }

    fn step(&self, place: &Place, cx: &mut App) -> Step {
        if let Some(file) = &place.file {
            match self.map.update(cx, |map, cx| map.reveal(file, cx)) {
                None => return Step::Wait,
                Some(false) if place.message.is_none() => return Step::Gone("The code map does not know that file."),
                Some(_) => {}
            }
        }
        let Some((session, message)) = place.session.as_ref().zip(place.message.as_ref()) else { return Step::Done };
        // The user went somewhere else while this was loading.
        if self.state.read(cx).shown() != Some(session) {
            return Step::Done;
        }
        if self.chat.update(cx, |chat, cx| chat.reveal(message, place.call.as_deref(), cx)) {
            return Step::Done;
        }
        let state = self.state.read(cx);
        let transcript = state.store.transcript(session);
        if transcript.is_some_and(|known| known.older.is_some()) {
            self.state.update(cx, |state, cx| state.load_older(session, cx));
            return Step::Wait;
        }
        if state.api.is_some() && !transcript.is_some_and(|known| known.loaded) {
            return Step::Wait;
        }
        Step::Gone("That message is not in the session any more.")
    }
}
