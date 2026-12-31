//! A session at a glance: what was asked last, what came back, and what it took.
//!
//! The palette shows it under a highlighted session, the session list beside a row the pointer rests on.

use std::time::Duration;

use banyan_client::Id;
use banyan_client::model::{MessageBody, Part};
use banyan_client::store::Change;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{StyledExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, SharedString, Subscription, Task, Window, div, px};

use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::views::fleet::card::money;
use crate::views::sessions::{brief, folder, title_of};

/// Passing over a list with the arrow keys must not read every session on the way.
const RESTS: Duration = Duration::from_millis(200);
/// An answer is cut here. The rest would not fit, and laying it out costs time.
const ENOUGH: usize = 1200;

pub struct Glance {
    state: Entity<AppState>,
    shown: Option<Id>,
    load: Option<Task<()>>,
    _changes: Subscription,
}

struct Facts {
    title: SharedString,
    line: SharedString,
    asked: Option<SharedString>,
    /// The message it comes from, so that a new one starts afresh.
    answer: Option<(Id, SharedString)>,
    loaded: bool,
}

impl Glance {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let changes = cx.subscribe(&state, |this, _, signal, cx| {
            let Signal::Store(change) = signal else { return };
            let of = match change {
                Change::Session(id) | Change::Transcript(id) | Change::Message { session: id, .. } => id,
                _ => return,
            };
            if this.shown.as_ref() == Some(of) {
                cx.notify();
            }
        });
        Self { state, shown: None, load: None, _changes: changes }
    }

    pub fn show(&mut self, id: Option<Id>, cx: &mut Context<Self>) {
        if id == self.shown {
            return;
        }
        self.shown = id.clone();
        self.load = id.map(|id| {
            let state = self.state.clone();
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(RESTS).await;
                state.update(cx, |state, cx| state.load_session(&id, cx));
            })
        });
        cx.notify();
    }
}

fn facts(state: &AppState, id: &Id) -> Option<Facts> {
    let info = &state.store.session(id)?.info;
    let family = state.store.family(id);
    let cost: f64 = family.iter().filter_map(|id| state.store.session(id)).map(|session| session.info.cost).sum();
    let model = info
        .model
        .as_ref()
        .map(|model| state.store.model(model).map_or(model.id.to_string(), |known| known.name.to_string()));
    let line = [
        Some(folder(&info.location.directory).to_owned()),
        model,
        (family.len() > 1).then(|| format!("{} agents", family.len())),
        (cost > 0.0).then(|| money(cost)),
        Some(brief(info.time.updated, now())),
    ];
    let transcript = state.store.transcript(id);
    let messages = transcript.map(|known| known.messages.as_slice()).unwrap_or_default();
    let asked = messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::User { text, .. } if !text.trim().is_empty() => Some(cut(text.trim()).into()),
        _ => None,
    });
    let answer = messages.iter().rev().find_map(|message| {
        let MessageBody::Assistant(said) = &message.body else { return None };
        said.content.iter().rev().find_map(|part| match part {
            Part::Text { text } if !text.trim().is_empty() => Some((message.id.clone(), cut(text.trim()).into())),
            _ => None,
        })
    });
    Some(Facts {
        title: title_of(info.title.as_deref()).to_owned().into(),
        line: line.into_iter().flatten().collect::<Vec<_>>().join(" · ").into(),
        asked,
        answer,
        loaded: transcript.is_some_and(|known| known.loaded),
    })
}

/// The start of a long text, up to a whole line where there is one.
fn cut(text: &str) -> String {
    if text.len() <= ENOUGH {
        return text.to_owned();
    }
    let start = &text[..text.floor_char_boundary(ENOUGH)];
    start.rfind('\n').filter(|at| *at > ENOUGH / 2).map_or(start, |at| &start[..at]).to_owned()
}

impl Render for Glance {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let found = self.shown.as_ref().and_then(|id| facts(self.state.read(cx), id));
        let Some(facts) = found else { return div().into_any_element() };
        let quiet = facts.asked.is_none() && facts.answer.is_none();
        v_flex()
            .size_full()
            .overflow_hidden()
            .p_3()
            .gap_2()
            .text_sm()
            .child(
                v_flex()
                    .flex_none()
                    .child(div().font_medium().truncate().child(facts.title))
                    .child(div().text_xs().text_color(p.muted).truncate().child(facts.line)),
            )
            .children(facts.asked.map(|text| {
                div()
                    .flex_none()
                    .pl_2()
                    .border_l_2()
                    .border_color(p.line_strong)
                    .text_color(p.muted)
                    .line_clamp(3)
                    .text_ellipsis()
                    .child(text)
            }))
            .children(facts.answer.map(|(id, text)| {
                let name = ElementId::from(SharedString::from(format!("glance-{id}")));
                // It is cut at the edge of the box, so it must not push the rest away.
                div().flex_1().min_h_0().overflow_hidden().child(TextView::markdown(name, text))
            }))
            .when(quiet, |glance| {
                let line = if facts.loaded { "Nothing was said yet." } else { "Reading the session" };
                glance.child(div().pt_1().min_h(px(40.)).text_color(p.faint).child(line))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_answer_is_cut_at_a_line_and_never_inside_a_letter() {
        assert_eq!(cut("short"), "short");
        let lines = "a line of words\n".repeat(200);
        let start = cut(&lines);
        assert!(start.len() <= ENOUGH && start.ends_with("words"));
        assert!(cut(&"é".repeat(ENOUGH)).chars().all(|letter| letter == 'é'));
    }
}
