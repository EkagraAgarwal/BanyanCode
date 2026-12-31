//! Sessions worth coming back to, for the places that show no session yet.

use banyan_client::Id;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, FontWeight, Hsla, Role, SharedString, div, px};

use crate::state::{AppState, now};
use crate::theme::Palette;
use crate::views::sessions::{brief, folder, needs_you, title_of, tool_client, unread};

/// Why a session is worth coming back to, the most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Why {
    NeedsYou,
    Working,
    New,
    Recent,
}

impl Why {
    fn words(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Working => "Working",
            Self::New => "Finished",
            Self::Recent => "",
        }
    }

    fn color(self, p: Palette) -> Hsla {
        match self {
            Self::NeedsYou => p.amber,
            Self::Working => p.lime,
            Self::New => p.leaf,
            Self::Recent => p.muted,
        }
    }
}

struct Session {
    id: Id,
    title: SharedString,
    /// Its folder, where that is not the open project.
    elsewhere: Option<SharedString>,
    age: SharedString,
    why: Why,
}

/// The sessions to offer. Ones another tool started are left out, unless they wait for an answer.
fn sessions(state: &AppState, most: usize) -> Vec<Session> {
    let now = now();
    let mut all: Vec<(Why, bool, f64, Session)> = Vec::new();
    for known in state.store.sessions.values().filter(|known| known.info.parent.is_none()) {
        let info = &known.info;
        let why = match () {
            _ if info.time.archived.is_some() => continue,
            _ if needs_you(state, &info.id) => Why::NeedsYou,
            _ if tool_client(&info.metadata).is_some() => continue,
            _ if known.run.is_live() => Why::Working,
            _ if unread(info.time.idle, info.time.viewed, None) => Why::New,
            _ => Why::Recent,
        };
        let away = info.location.directory != state.directory;
        let session = Session {
            id: info.id.clone(),
            title: title_of(info.title.as_deref()).to_owned().into(),
            elsewhere: away.then(|| folder(&info.location.directory).to_owned().into()),
            age: brief(info.time.updated, now).into(),
            why,
        };
        all.push((why, away, -info.time.updated, session));
    }
    all.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
    all.into_iter().take(most).map(|(.., session)| session).collect()
}

/// One row for each session to come back to. Empty when there is none.
pub fn rows(state: &Entity<AppState>, most: usize, p: Palette, cx: &App) -> Vec<AnyElement> {
    let row = |session: Session| {
        let (state, id) = (state.clone(), session.id.clone());
        h_flex()
            .id(SharedString::from(format!("again-{}", session.id)))
            .role(Role::Button)
            .aria_label(session.title.clone())
            .tab_index(0)
            .h(px(32.))
            .w_full()
            .px_2()
            .gap_2()
            .rounded(p.corners.normal)
            .text_sm()
            .cursor_pointer()
            .hover(|row| row.bg(p.lifted))
            .focus_visible(|row| row.bg(p.lifted))
            .on_click(move |_, _, cx| state.update(cx, |state, cx| state.open(id.clone(), cx)))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(session.why.color(p)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(session.why < Why::Recent, |title| title.font_weight(FontWeight::MEDIUM))
                    .child(session.title),
            )
            .children(
                session
                    .elsewhere
                    .map(|name| div().flex_none().max_w(px(110.)).truncate().text_xs().text_color(p.faint).child(name)),
            )
            .when(session.why < Why::Recent, |row| {
                row.child(div().flex_none().text_xs().text_color(session.why.color(p)).child(session.why.words()))
            })
            .child(div().flex_none().min_w(px(26.)).text_right().text_xs().text_color(p.muted).child(session.age))
            .into_any_element()
    };
    sessions(state.read(cx), most).into_iter().map(row).collect()
}

// Needs the toolkit's headless app, which comes with the driver feature.
#[cfg(all(test, feature = "driver"))]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::settings::Settings;
    use crate::state::Source;

    #[gpui_kit::test]
    fn what_needs_an_answer_comes_first_and_other_tools_stay_out(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Settings::load(cx);
        });
        let state = cx.update(|cx| cx.new(|cx| AppState::new(Source::Demo(None), cx)));
        cx.update(|cx| {
            let state = state.read(cx);
            let found = sessions(state, 50);
            assert!(found.len() > 3);
            assert!(found.is_sorted_by_key(|session| session.why));
            for session in &found {
                let info = &state.store.session(&session.id).unwrap().info;
                assert!(info.parent.is_none() && info.time.archived.is_none());
                assert!(tool_client(&info.metadata).is_none() || session.why == Why::NeedsYou);
            }
            assert_eq!(sessions(state, 2).len(), 2);
        });
    }
}
