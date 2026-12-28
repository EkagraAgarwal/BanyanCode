//! Finding and reaching things. Every feature is one file here and one entry in [`FEATURES`], off until
//! it is switched on in the settings.

// Shared by the features below, so parts of these go unused while only some are taken.
#[allow(dead_code)]
mod picker;
#[allow(dead_code)]
mod reach;

use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Action, AnyView, App, Div, Entity, Stateful, Window, div, px};

#[allow(unused_imports)]
pub use self::reach::{Reach, view_name, view_of};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;
use crate::views::{chat::Chat, map::CodeMap};

// One module to a line, with a line between, so features can be taken one by one.
//
mod search;
//
mod saved;
//
mod trail;
//
mod switcher;
//
mod bookmarks;
//
mod jump;
//
mod goto;
//
mod in_view;
//
mod steps;
//
mod outline;
//
pub mod links;
//
// crumbs
//
pub mod left_off;
//

pub struct Feature {
    /// What the settings file remembers.
    pub id: &'static str,
    pub label: &'static str,
    pub line: &'static str,
    /// The action whose shortcut the settings show.
    pub action: fn() -> Box<dyn Action>,
    /// Binds its shortcuts. A shortcut with no listener does nothing, so this runs even while it is off.
    pub keys: fn(&mut App),
    /// Makes its layer when it is switched on. Dropped again when it is switched off.
    pub make: fn(Reach, &mut Window, &mut App) -> AnyView,
    /// Adds its action listeners to the window's root element.
    pub listen: fn(Stateful<Div>, &AnyView) -> Stateful<Div>,
}

pub const FEATURES: &[Feature] = &[
    search::FEATURE,
    //
    saved::FEATURE,
    //
    trail::FEATURE,
    //
    switcher::FEATURE,
    //
    bookmarks::FEATURE,
    //
    jump::FEATURE,
    //
    goto::FEATURE,
    //
    in_view::FEATURE,
    //
    steps::FEATURE,
    //
    outline::FEATURE,
    //
    links::FEATURE,
    //
    // crumbs
    //
    left_off::FEATURE,
    //
];

pub fn bind_keys(cx: &mut App) {
    for feature in FEATURES {
        (feature.keys)(cx);
    }
}

pub fn is_on(id: &str, cx: &App) -> bool {
    Settings::get(cx).finding.contains(id)
}

/// The layers of the features that are on, drawn over the window by the shell.
pub struct Layers {
    reach: Reach,
    made: Vec<(&'static Feature, AnyView)>,
}

impl Layers {
    pub fn new(state: Entity<AppState>, chat: Entity<Chat>, map: Entity<CodeMap>) -> Self {
        Self { reach: Reach::new(state, chat, map), made: Vec::new() }
    }

    /// Follows the settings, then adds every layer and its listeners to the window's root element.
    pub fn attach(&mut self, root: Stateful<Div>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.made.retain(|(feature, _)| is_on(feature.id, cx));
        for feature in FEATURES {
            if is_on(feature.id, cx) && !self.made.iter().any(|(made, _)| made.id == feature.id) {
                self.made.push((feature, (feature.make)(self.reach.clone(), window, cx)));
            }
        }
        self.made.iter().fold(root, |root, (feature, view)| (feature.listen)(root, view).child(view.clone()))
    }
}

/// One switch per feature, for the settings window.
pub fn switches(window: &Window, cx: &App) -> Div {
    let p = Palette::of(cx);
    v_flex()
        .gap_1()
        .when(!FEATURES.is_empty(), |list| {
            list.child(div().pt_3().text_sm().text_color(p.muted).child("Finding things (try out)"))
        })
        .children(FEATURES.iter().map(|feature| {
            let id = feature.id;
            h_flex()
                .gap_3()
                .py_1()
                .child(Switch::new(id).checked(is_on(id, cx)).accessibility_label(feature.label).on_click(
                    move |&on, _, cx| {
                        Settings::change(cx, |s| {
                            if on {
                                s.finding.insert(id.to_owned());
                                return;
                            }
                            s.finding.remove(id);
                        })
                    },
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().child(feature.label))
                        .child(div().text_xs().text_color(p.muted).child(feature.line)),
                )
                .children(Kbd::global_binding_for_action((feature.action)().as_ref(), window))
                .pr(px(8.))
        }))
}
