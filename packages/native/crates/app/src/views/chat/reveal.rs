//! Scrolling the chat to one message and marking it for a moment.

use std::time::Duration;

use banyan_client::Id;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Global, Window, div, px};

use super::Chat;
use super::transcript::{Item, Kind, Row};
use crate::settings::Settings;
use crate::theme::Palette;

/// Long enough to find the row, short enough not to linger while reading.
const MARK: Duration = Duration::from_millis(3500);

/// The row the user was just taken to.
#[derive(Default)]
struct Marked {
    key: Option<gpui_kit::SharedString>,
    generation: u64,
}

impl Global for Marked {}

impl Chat {
    /// Puts a message at the top of the transcript. False when it is not in the shown transcript.
    pub fn reveal(&mut self, message: &str, call: Option<&str>, cx: &mut Context<Self>) -> bool {
        self.dirty = true;
        self.sync(cx);
        let Some(ix) = row_of(&self.rows, message, call) else { return false };
        let key = self.rows[ix].key.clone();
        if call.is_some() && matches!(self.rows[ix].kind, Kind::Group(_)) {
            self.toggled.insert(key.clone());
        }
        self.scroller.update(cx, |scroller, cx| {
            scroller.remeasure_items(ix..ix + 1, cx);
            // One row above keeps what led to it in sight.
            scroller.scroll_to_item(ix.saturating_sub(1), cx)
        });
        let marked = cx.default_global::<Marked>();
        marked.key = Some(key);
        marked.generation += 1;
        let generation = marked.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MARK).await;
            this.update(cx, |_, cx| {
                let marked = cx.default_global::<Marked>();
                if marked.generation == generation {
                    marked.key = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
        true
    }

    /// The message at the top of the transcript, or None while it follows the newest.
    pub fn reading(&self, cx: &gpui_kit::App) -> Option<Id> {
        let scroller = self.scroller.read(cx);
        if scroller.is_following_tail() {
            return None;
        }
        let row = self.rows.get(scroller.logical_scroll_top().item_ix)?;
        Some(row.key.rsplit_once(':').map_or(row.key.as_ref(), |(message, _)| message).into())
    }

    pub(super) fn marked_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let marked = cx.try_global::<Marked>().and_then(|marked| marked.key.clone());
        let here = marked.is_some() && self.rows.get(ix).map(|row| &row.key) == marked.as_ref();
        let row = self.row(ix, window, cx);
        let row = if Settings::get(cx).chat_strip { self.overview.note(ix, row) } else { row };
        if !here {
            return row;
        }
        let p = Palette::of(cx);
        div().w_full().rounded(px(8.)).border_1().border_color(p.lime).bg(p.raised).child(row).into_any_element()
    }
}

/// The row that shows a message, or one part of it: a tool call by its id, anything else by its number.
pub(super) fn row_of(rows: &[Row], message: &str, call: Option<&str>) -> Option<usize> {
    let has = |item: &Item| match item {
        Item::Tool(found) => &*found.message == message && call.is_none_or(|call| call == found.id),
        Item::Agent(found) => &*found.call.message == message && call.is_none_or(|call| call == found.call.id),
        _ => false,
    };
    let named = |row: &Row| row.key.strip_prefix(message).and_then(|rest| rest.strip_prefix(':')) == call;
    let exact = rows.iter().position(|row| match &row.kind {
        _ if call.is_some() && named(row) => true,
        Kind::One(item) => has(item),
        Kind::Group(items) => items.iter().any(|item| has(item)),
        Kind::End { .. } => false,
    });
    let first = || rows.iter().position(|row| row.key.strip_prefix(message).is_some_and(|rest| rest.starts_with(':')));
    if call.is_some() { exact.or_else(first) } else { first().or(exact) }
}
