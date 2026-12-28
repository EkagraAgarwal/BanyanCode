//! The lab: unusual views of the same work, each off until the user switches it on.
//!
//! A view is one file here with a `VIEW` constant. It lists itself with one `mod` line and one line in `views!`.

pub mod cutaway;
pub mod eye;
pub mod layers;
pub mod forest;
pub mod library;
pub mod parts;
pub mod timelapse;
pub mod tunnels;
pub mod tour;
pub mod walk;
pub mod flipbook;
pub mod library;
pub mod parts;
pub mod poster;
pub mod sheets;
pub mod pip;
pub mod twins;

use std::collections::HashMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, StyleRefinement, Subscription, Window, div, px};

use self::library::Library;
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;

/// Calls the macro with one view per line, so views can be added on separate branches without clashing.
macro_rules! views {
    ($($module:ident;)*) => {
        pub const VIEWS: &[LabView] = &[$($module::VIEW),*];
    };
}

views! {
    timelapse;
    tunnels;
    layers;
    tour;
    forest;
    walk;
    cutaway;
    poster;
    flipbook;
    pip;
    twins;
}

/// What a lab view gets to work with.
#[derive(Clone)]
pub struct Kit {
    pub state: Entity<AppState>,
    pub library: Entity<Library>,
}

pub struct LabView {
    /// Key in the settings file.
    pub id: &'static str,
    pub name: &'static str,
    /// One or two short sentences: what it shows and what that is good for.
    pub about: &'static str,
    pub icon: &'static str,
    pub open: fn(Kit, &mut Window, &mut App) -> AnyView,
}

pub struct Lab {
    kit: Kit,
    shown: Option<&'static str>,
    opened: HashMap<&'static str, AnyView>,
    _subscription: Subscription,
}

impl Lab {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = cx.new(|cx| Library::new(state.clone(), cx));
        Self {
            kit: Kit { state, library },
            shown: None,
            opened: HashMap::new(),
            _subscription: cx.observe_global_in::<Settings>(window, |lab, _, cx| {
                lab.opened.retain(|id, _| Settings::get(cx).lab.contains(*id));
                lab.shown = lab.shown.filter(|id| Settings::get(cx).lab.contains(*id));
                cx.notify();
            }),
        }
    }

    pub fn go(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        self.shown = id;
        cx.notify();
    }

    fn switch(id: &'static str, on: bool, cx: &mut App) {
        Settings::change(cx, |settings| {
            if on {
                settings.lab.insert(id.to_owned());
            } else {
                settings.lab.remove(id);
            }
        });
    }

    fn strip(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on = Settings::get(cx).lab.clone();
        let chip = |id: Option<&'static str>, name: &'static str| {
            Button::new(name)
                .ghost()
                .small()
                .label(name)
                .selected(self.shown == id)
                .on_click(cx.listener(move |lab, _, _, cx| lab.go(id, cx)))
        };
        h_flex()
            .flex_none()
            .flex_wrap()
            .px_3()
            .pb_2()
            .gap_1()
            .border_b_1()
            .border_color(p.line)
            .child(chip(None, "All experiments"))
            .children(VIEWS.iter().filter(|view| on.contains(view.id)).map(|view| chip(Some(view.id), view.name)))
    }

    fn shelf(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on = Settings::get(cx).lab.clone();
        let cards = VIEWS.iter().map(|view| {
            let enabled = on.contains(view.id);
            v_flex()
                .w(px(300.))
                .p_3()
                .gap_2()
                .rounded(px(10.))
                .border_1()
                .border_color(p.line_strong)
                .bg(p.raised)
                .child(
                    h_flex()
                        .gap_2()
                        .child(Icon::empty().path(view.icon).small().text_color(p.muted))
                        .child(div().flex_1().min_w_0().truncate().font_medium().child(view.name))
                        .child(
                            Switch::new(view.id)
                                .checked(enabled)
                                .tooltip(if enabled { "Switch off" } else { "Switch on" })
                                .on_click(|on, _, cx| Self::switch(view.id, *on, cx)),
                        ),
                )
                .child(div().flex_1().text_sm().text_color(p.muted).child(view.about))
                .child(h_flex().child(Button::new((view.id, 1usize)).small().label("Open").on_click(cx.listener(
                    move |lab, _, _, cx| {
                        Self::switch(view.id, true, cx);
                        lab.go(Some(view.id), cx);
                    },
                ))))
        });
        div().flex_1().min_h_0().overflow_y_scrollbar().child(
            v_flex()
                .p_4()
                .gap_3()
                .child(div().text_sm().text_color(p.muted).child(
                    "Experiments with the tree and the code map. Each one stays off until you switch it on here.",
                ))
                .child(h_flex().flex_wrap().items_stretch().gap_3().children(cards)),
        )
    }
}

impl Render for Lab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let shown = self.shown.and_then(|id| VIEWS.iter().find(|view| view.id == id));
        let page = match shown {
            Some(view) => {
                let kit = self.kit.clone();
                let opened = self.opened.entry(view.id).or_insert_with(|| (view.open)(kit, window, cx)).clone();
                let page = opened.cached(StyleRefinement::default().size_full());
                div().flex_1().min_h_0().child(page).into_any_element()
            }
            None => self.shelf(p, cx).into_any_element(),
        };
        v_flex().id("lab").size_full().child(self.strip(p, cx)).child(page)
    }
}
