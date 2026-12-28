//! Fetches the steps of a session that is not open, without opening it.

use banyan_client::api::SessionQuery;
use banyan_client::{Api, ApiError, Id};
use gpui_kit::{AsyncApp, Entity};

use crate::state::{AppState, Signal};

const PAGE: u32 = 200;
/// Pages per agent. A longer run says in the view that its start is missing.
const PAGES: usize = 10;

pub async fn steps(state: Entity<AppState>, api: Api, root: Id, cx: &mut AsyncApp) -> Result<(), ApiError> {
    let query = SessionQuery { parent: Some(Some(root.to_string())), limit: 100, ..Default::default() };
    let helpers = api.sessions(query).await?.items;
    let family: Vec<Id> = std::iter::once(root).chain(helpers.iter().map(|info| info.id.clone())).collect();
    state.update(cx, |state, cx| {
        let change = state.store.set_sessions(helpers);
        cx.emit(Signal::Store(change));
    });
    for id in family {
        let known = state.update(cx, |state, _| {
            state.store.transcript(&id).filter(|known| known.loaded).map(|known| known.older.clone())
        });
        let mut older = match known {
            Some(older) => older,
            None => {
                let page = api.messages(&id, PAGE, None).await?;
                let older = page.older.clone();
                state.update(cx, |state, cx| {
                    let change = state.store.set_messages(&id, page.items, page.older);
                    cx.emit(Signal::Store(change));
                    cx.notify();
                });
                older
            }
        };
        for _ in 1..PAGES {
            let Some(cursor) = older else { break };
            let page = api.messages(&id, PAGE, Some(cursor)).await?;
            older = page.older.clone();
            state.update(cx, |state, cx| {
                let change = state.store.prepend_messages(&id, page.items, page.older);
                cx.emit(Signal::Store(change));
                cx.notify();
            });
        }
    }
    Ok(())
}
