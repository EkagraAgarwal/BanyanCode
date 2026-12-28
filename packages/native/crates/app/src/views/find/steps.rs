//! Step through a session: from edit to edit, problem to problem, and so on, with a note that says where.

use std::time::Duration;

use banyan_client::steps::{Pick, Stop, step, stops};
use banyan_client::{Id, Place};
use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Div, Entity, KeyBinding, SharedString, Stateful, Task, Window, actions, div, px,
};

use super::{Feature, Reach};
use crate::theme::Palette;
use crate::views::chat::over;
use crate::words;

actions!(banyan_find, [NextStop, PreviousStop, NextKind, PreviousKind]);

pub const FEATURE: Feature = Feature {
    id: "steps",
    label: "Step through a session",
    line: "Goes to the next or previous message of yours, edit, command, problem or agent. Add Shift to change which.",
    action: || Box::new(NextStop),
    keys,
    make: |reach, _, cx| cx.new(|cx| Steps::new(reach, cx)).into(),
    listen,
};

/// Long enough to read the note and press again.
const SHOWN: Duration = Duration::from_millis(4500);

fn keys(cx: &mut App) {
    // The chat input would add a second cursor on these, so they are bound again inside inputs.
    for context in [None, Some("Input")] {
        cx.bind_keys([
            KeyBinding::new("alt-down", NextStop, context),
            KeyBinding::new("alt-up", PreviousStop, context),
            KeyBinding::new("alt-shift-down", NextKind, context),
            KeyBinding::new("alt-shift-up", PreviousKind, context),
        ]);
    }
}

fn listen(root: Stateful<Div>, view: &AnyView) -> Stateful<Div> {
    let Ok(steps) = view.clone().downcast::<Steps>() else { return root };
    let [next, previous, kind, back] = [(); 4].map(|_| steps.clone());
    root.on_action(move |_: &NextStop, _, cx| next.update(cx, |steps, cx| steps.step(1, cx)))
        .on_action(move |_: &PreviousStop, _, cx| previous.update(cx, |steps, cx| steps.step(-1, cx)))
        .on_action(move |_: &NextKind, _, cx| kind.update(cx, |steps, cx| steps.turn(1, cx)))
        .on_action(move |_: &PreviousKind, _, cx| back.update(cx, |steps, cx| steps.turn(-1, cx)))
}

/// Decides where to go. The chat draws the note, so this draws nothing.
struct Steps {
    reach: Reach,
    pick: Pick,
    last: Option<Stop>,
    /// What was at the top of the chat when the note went away. Something else there now means the user moved on.
    left: Option<Id>,
    note: Entity<Note>,
    hide: Option<Task<()>>,
}

impl Steps {
    fn new(reach: Reach, cx: &mut Context<Self>) -> Self {
        let note = cx.new(|_| Note { reach: reach.clone(), said: None });
        over::put(Some(note.clone().into()), cx);
        cx.on_release(|_, cx| over::put(None, cx)).detach();
        Self { reach, pick: Pick::default(), last: None, left: None, note, hide: None }
    }

    /// Problems come from every agent in the session, in the order they happened. The rest from the shown one.
    fn stops(&self, cx: &App) -> Vec<Stop> {
        let state = self.reach.state.read(cx);
        let from =
            if self.pick == Pick::Problems { state.family() } else { state.shown().cloned().into_iter().collect() };
        let mut all: Vec<Stop> = from
            .iter()
            .filter_map(|id| {
                let revert = state.store.session(id).and_then(|session| session.info.revert.as_ref());
                let revert = revert.map(|revert| revert.message.as_str());
                let messages = &state.store.transcript(id)?.messages;
                Some(stops(id, messages, state.playhead, revert, self.pick, words::action))
            })
            .flatten()
            .collect();
        if self.pick == Pick::Problems {
            all.sort_by(|a, b| a.at.total_cmp(&b.at));
        }
        all
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let state = self.reach.state.read(cx);
        let Some(shown) = state.shown().cloned() else { return };
        let transcript = state.store.transcript(&shown);
        let older = by < 0 && transcript.is_some_and(|known| known.older.is_some());
        let top = self.reach.chat.read(cx).reading(cx);
        let reading = top.as_ref().and_then(|id| Some(transcript?.get(id)?.time.created));
        let stayed = self.hide.is_some() || self.left == top;
        let from = self.last.as_ref().filter(|last| last.session == shown && stayed);
        let stops = self.stops(cx);
        let Some(ix) = step(&stops, from, reading, by) else {
            let others = stops.len() - usize::from(from.is_some_and(|from| stops.iter().any(|stop| stop.is(from))));
            let (way, back) = if by > 0 { ("later", "earlier") } else { ("earlier", "later") };
            let what = self.pick.name(true);
            let loaded = if older { " in the loaded messages" } else { "" };
            let text = match others {
                _ if stops.is_empty() && !older => format!("No {what} in this chat"),
                0 => format!("No {way} {what}{loaded}"),
                _ => format!("No {way} {what}{loaded}, {others} {back}"),
            };
            let said = Said { text: text.into(), older: older.then_some(shown), ..Said::default() };
            return self.say(said, cx);
        };
        let stop = stops[ix].clone();
        let state = self.reach.state.read(cx);
        let agent = state
            .store
            .session(&stop.session)
            .filter(|session| self.pick == Pick::Problems && session.info.parent.is_some())
            .and_then(|session| session.info.agent.clone());
        let said = Said {
            head: format!("{} {} of {}", self.pick.name(false), ix + 1, stops.len()).into(),
            text: stop.text.clone().into(),
            agent: agent.map(|agent| format!("in {agent}").into()),
            failed: stop.failed,
            older: None,
        };
        let place = Place {
            session: Some(stop.session.clone()),
            message: Some(stop.message.clone()),
            call: stop.spot.clone(),
            at: state.playhead,
            ..Place::default()
        };
        self.last = Some(stop);
        self.reach.go(place, cx);
        self.say(said, cx);
    }

    fn turn(&mut self, by: isize, cx: &mut Context<Self>) {
        self.pick = self.pick.turn(by);
        let count = self.stops(cx).len();
        let head = format!("Stepping through {}", self.pick.name(true)).into();
        let text = if count == 0 { "none here".to_owned() } else { format!("{count} here") };
        self.say(Said { head, text: text.into(), ..Said::default() }, cx);
    }

    fn say(&mut self, said: Said, cx: &mut Context<Self>) {
        self.note.update(cx, |note, cx| {
            note.said = Some(said);
            cx.notify();
        });
        // The chat may not have drawn since this feature was switched on.
        self.reach.chat.update(cx, |_, cx| cx.notify());
        self.hide = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOWN).await;
            this.update(cx, |this, cx| {
                this.hide = None;
                this.left = this.reach.chat.read(cx).reading(cx);
                this.note.update(cx, |note, cx| {
                    note.said = None;
                    cx.notify();
                });
            })
            .ok();
        }));
    }
}

impl Render for Steps {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Default)]
struct Said {
    head: SharedString,
    text: SharedString,
    agent: Option<SharedString>,
    failed: bool,
    /// The session whose older messages may hold more stops.
    older: Option<Id>,
}

struct Note {
    reach: Reach,
    said: Option<Said>,
}

impl Render for Note {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let Some(said) = &self.said else { return div().into_any_element() };
        let older = said.older.clone();
        h_flex()
            .id("steps-note")
            .occlude()
            .max_w_full()
            .min_w_0()
            .gap_2()
            .px_3()
            .h(px(32.))
            .rounded(px(8.))
            .border_1()
            .border_color(if said.failed { p.coral } else { p.line_strong })
            .bg(p.lifted)
            .text_sm()
            .when(!said.head.is_empty(), |note| {
                note.child(div().flex_none().text_color(p.muted).child(said.head.clone()))
            })
            .child(div().min_w_0().truncate().text_color(p.text).child(said.text.clone()))
            .children(said.agent.clone().map(|agent| div().flex_none().text_color(p.muted).child(agent)))
            .when_some(older, |note, id| {
                note.child(Button::new("steps-older").xsmall().label("Load older").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.reach.state.update(cx, |state, cx| state.load_older(&id, cx));
                    },
                )))
            })
            .into_any_element()
    }
}
