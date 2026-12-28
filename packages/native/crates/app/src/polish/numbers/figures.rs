//! The title bar's cost and context, and the tree's step counts.

use banyan_client::{MessageBody, numbers};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, div};

use crate::polish::Switch;
use crate::state::AppState;
use crate::theme::Palette;

pub const PLAIN: Switch = Switch {
    id: "numbers-plain",
    label: "Numbers that read well",
    hint: "Costs under a cent say so, 100% means full, and long counts are grouped. Hover the title bar for the exact figures.",
};

/// What the open session and its agents cost so far.
pub fn cost(dollars: f64, sessions: usize, p: Palette, cx: &App) -> AnyElement {
    if !PLAIN.on(cx) {
        return figure("title-cost", format!("${dollars:.2}"), None, p);
    }
    let who = match sessions {
        ..=1 => "This session".to_owned(),
        more => format!("This session and {}", numbers::count(more - 1, "agent", "agents")),
    };
    let exact = match dollars {
        ..1.0 => format!("${dollars:.4}"),
        _ => format!("${dollars:.2}"),
    };
    figure("title-cost", numbers::money(dollars), Some(format!("{who} cost {exact} so far")), p)
}

/// How full the shown session's context is.
pub fn context(used: f32, state: &AppState, p: Palette, cx: &App) -> AnyElement {
    if !PLAIN.on(cx) {
        return figure("title-context", format!("{:.0}% of context", used * 100.0), None, p);
    }
    let exact = room(state).map(|(used, room)| {
        format!("{} of {} tokens in the last step", numbers::grouped(used as u64), numbers::grouped(room as u64))
    });
    figure("title-context", format!("{} of context", numbers::percent(used.into())), exact, p)
}

/// Tokens the last finished step used and the most the model takes.
fn room(state: &AppState) -> Option<(f64, f64)> {
    let transcript = state.store.transcript(state.shown()?)?;
    transcript.messages.iter().rev().find_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => {
            Some((assistant.tokens?.total(), state.store.model(&assistant.model)?.limit.context))
        }
        _ => None,
    })
}

fn figure(id: &'static str, text: String, exact: Option<String>, p: Palette) -> AnyElement {
    let base = div().text_sm().text_color(p.muted).child(text);
    match exact {
        Some(exact) => {
            base.id(id).tooltip(move |window, cx| Tooltip::new(exact.clone()).build(window, cx)).into_any_element()
        }
        None => base.into_any_element(),
    }
}

/// What a finished agent's label says: "Done", "Done, 1 step", "Done, 1,240 steps".
pub fn done(calls: usize, cx: &App) -> String {
    match calls {
        0 => "Done".to_owned(),
        _ if PLAIN.on(cx) => format!("Done, {}", numbers::count(calls, "step", "steps")),
        1 => "Done, 1 step".to_owned(),
        _ => format!("Done, {calls} steps"),
    }
}
