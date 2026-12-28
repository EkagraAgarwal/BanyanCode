//! Holds the app window's content and lets a piece reopen it on another source.

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, WeakEntity, Window, div};

use super::{OpenStart, Piece, active, open};
use crate::settings::Settings;
use crate::shell::Shell;
use crate::state::{AppState, Source};

pub struct Host {
    state: Entity<AppState>,
    shell: Entity<Shell>,
}

struct Current(WeakEntity<Host>);

impl Global for Current {}

impl Host {
    pub fn new(source: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Current(cx.weak_entity()));
        cx.observe_global::<Settings>(|_, cx| cx.notify()).detach();
        let host = Self::build(source, window, cx);
        cx.defer_in(window, |host, window, cx| host.begin(window, cx));
        host
    }

    fn build(source: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| AppState::new(source, cx));
        let shell = cx.new(|cx| Shell::new(state.clone(), window, cx));
        Self { state, shell }
    }

    fn begin(&self, window: &mut Window, cx: &mut Context<Self>) {
        for begin in active(cx).into_iter().filter_map(|piece| piece.begin) {
            begin(&self.state, window, cx);
        }
    }
}

/// Drops the open source with everything it was doing, and opens the app again on another one.
#[allow(dead_code)]
pub fn launch(source: Source, window: &mut Window, cx: &mut App) {
    let Some(host) = cx.try_global::<Current>().and_then(|current| current.0.upgrade()) else { return };
    window.defer(cx, move |window, cx| {
        host.update(cx, |host, cx| {
            *host = Host::build(source, window, cx);
            host.begin(window, cx);
            cx.notify();
        });
    });
}

pub fn begin(piece: &Piece, window: &mut Window, cx: &mut App) {
    let state = cx.try_global::<Current>().and_then(|host| host.0.upgrade()).map(|host| host.read(cx).state.clone());
    if let (Some(state), Some(begin)) = (state, piece.begin) {
        begin(&state, window, cx);
    }
}

/// Asks for a new picture of the bars and overlays.
#[allow(dead_code)]
pub fn refresh(cx: &mut App) {
    if let Some(host) = cx.try_global::<Current>().and_then(|current| current.0.upgrade()) {
        host.update(cx, |_, cx| cx.notify());
    }
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pieces = active(cx);
        let state = self.state.clone();
        let bars: Vec<_> = pieces.iter().filter_map(|piece| piece.bar?(&state, window, cx)).collect();
        let overlays: Vec<_> = pieces.iter().filter_map(|piece| piece.overlay?(&state, window, cx)).collect();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .on_action(cx.listener(|host, _: &OpenStart, window, cx| open(host.state.clone(), window, cx)))
            .child(div().flex_1().min_h_0().w_full().child(self.shell.clone()))
            .children(bars)
            .children(overlays)
    }
}
