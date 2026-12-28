//! Optional features under trial. All are off until the user switches one on in the settings.
//!
//! A feature is one entry in [`registry`], one view here and its logic in `banyan_client::lab`.
//! [`Lab`] starts the ones that are on, shows them beside the stage, and collects their nudges:
//! one line about a problem with a message the user may send to the agent.

// Which parts are in use depends on the features this build carries.
#![allow(dead_code)]

mod acts;
mod radar;
mod pulse;
mod claims;
mod board;
mod playbooks;
mod away;
mod fuel;
mod lessons;
mod drift;
mod registry;
mod scores;
mod tripwires;
mod rollcall;
mod wires;

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use banyan_client::{Change, Id};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, AnyView, App, Context, Div, Entity, Hsla, KeyBinding, SharedString, StyleRefinement,
    Subscription, WeakEntity, Window, div, px,
};

pub use registry::FEATURES;

use crate::settings::Settings;
use crate::state::{AppState, Signal};
use crate::theme::Palette;

/// One optional feature, as the settings list it.
pub struct Feature {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// A Lucide icon name.
    pub icon: &'static str,
    /// The shortcut that opens its panel.
    pub key: &'static str,
    pub start: fn(Entity<AppState>, WeakEntity<Lab>, &mut Window, &mut App) -> Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warn,
    Bad,
}

impl Tone {
    pub fn color(self, p: Palette) -> Hsla {
        match self {
            Self::Info => p.lime,
            Self::Warn => p.amber,
            Self::Bad => p.coral,
        }
    }
}

/// The count on a feature's button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Badge {
    pub count: usize,
    pub tone: Tone,
}

type CurrentBadge = Box<dyn Fn(&App) -> Option<Badge>>;

/// A feature that is switched on.
pub struct Running {
    view: AnyView,
    badge: CurrentBadge,
    watch: Watch,
}

/// Repaints the strip when the feature's view changes. Taken once, when the lab adopts it.
type Watch = Box<dyn FnOnce(&mut Context<Lab>) -> Subscription>;

impl Running {
    pub fn new<V: Render>(view: Entity<V>, badge: fn(&V, &App) -> Option<Badge>) -> Self {
        let (known, watched) = (view.clone(), view.clone());
        Self {
            view: view.into(),
            badge: Box::new(move |cx| badge(known.read(cx), cx)),
            watch: Box::new(move |cx| cx.observe(&watched, |_, _, cx| cx.notify())),
        }
    }
}

/// A problem worth a line above the stage. Nothing is sent until the user says so.
#[derive(Clone, Debug, PartialEq)]
pub struct Nudge {
    /// The same key replaces the line, and a dismissed key stays away.
    pub key: String,
    pub feature: &'static str,
    pub tone: Tone,
    pub text: SharedString,
    pub session: Id,
    /// A message the user may send to the agent.
    pub steer: Option<SharedString>,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = lab, no_json)]
pub struct OpenLab(pub &'static str);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(FEATURES.iter().map(|feature| KeyBinding::new(feature.key, OpenLab(feature.id), None)));
}

/// A file of a feature's own, beside the settings file.
pub fn file(name: &str) -> Option<PathBuf> {
    let settings = crate::settings::path()?;
    let stem = settings.file_stem()?.to_string_lossy().into_owned();
    Some(settings.with_file_name(format!("{stem}.{name}.json")))
}

struct Started {
    view: AnyView,
    badge: CurrentBadge,
    _watch: Subscription,
}

pub struct Lab {
    state: Entity<AppState>,
    running: BTreeMap<&'static str, Started>,
    open: Option<&'static str>,
    nudges: Vec<Nudge>,
    dismissed: HashSet<String>,
    _subscriptions: Vec<Subscription>,
}

impl Lab {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe_global_in::<Settings>(window, |this, window, cx| this.sync(window, cx)),
            cx.subscribe(&state, |this, _, signal, cx| match signal {
                Signal::Stage => this.close(cx),
                Signal::Store(Change::Sessions | Change::Session(_)) => this.follow(cx),
                _ => {}
            }),
        ];
        let mut this = Self {
            state,
            running: BTreeMap::new(),
            open: None,
            nudges: Vec::new(),
            dismissed: HashSet::new(),
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = Settings::get(cx).lab.clone();
        self.running.retain(|id, _| on.contains(*id));
        self.nudges.retain(|nudge| on.contains(nudge.feature));
        self.open = self.open.filter(|id| on.contains(*id));
        for feature in FEATURES.iter().filter(|feature| on.contains(feature.id)) {
            if self.running.contains_key(feature.id) {
                continue;
            }
            let running = (feature.start)(self.state.clone(), cx.weak_entity(), window, cx);
            let started = Started { view: running.view, badge: running.badge, _watch: (running.watch)(cx) };
            self.running.insert(feature.id, started);
        }
        self.follow(cx);
        cx.notify();
    }

    /// Features look at every running agent, so their transcripts load even when not on screen.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.running.is_empty() {
            return;
        }
        self.state.update(cx, |state, cx| {
            let live = state.store.sessions.values().filter(|session| session.run.is_live());
            for id in live.map(|session| session.info.id.clone()).collect::<Vec<_>>() {
                state.watch(id, cx);
            }
        });
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            cx.notify();
        }
    }

    /// Opens a feature's panel, or closes it when it is already open. False when it is switched off.
    pub fn toggle(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.running.contains_key(id) {
            return false;
        }
        self.open = if self.open == Some(id) { None } else { Some(id) };
        if let (Some(id), Some(focus)) = (self.open, cx.try_global::<PanelFocus>().map(|focus| focus.0.clone()))
            && let Some(handle) = focus.get(id)
        {
            handle.focus(window, cx);
        }
        cx.notify();
        true
    }

    /// Shows a line above the stage, unless the user dismissed that one before.
    pub fn offer(&mut self, nudge: Nudge, cx: &mut Context<Self>) {
        if self.dismissed.contains(&nudge.key) || self.nudges.contains(&nudge) {
            return;
        }
        match self.nudges.iter_mut().find(|known| known.key == nudge.key) {
            Some(known) => *known = nudge,
            None => self.nudges.push(nudge),
        }
        cx.notify();
    }

    /// Takes a line back once its problem is gone.
    pub fn withdraw(&mut self, key: &str, cx: &mut Context<Self>) {
        let before = self.nudges.len();
        self.nudges.retain(|nudge| nudge.key != key);
        if self.nudges.len() != before {
            cx.notify();
        }
    }

    fn dismiss(&mut self, key: String, cx: &mut Context<Self>) {
        self.nudges.retain(|nudge| nudge.key != key);
        self.dismissed.insert(key);
        cx.notify();
    }
}

/// Where the keyboard goes when a panel opens. A panel registers its handle with [`focus_with`].
#[derive(Default)]
struct PanelFocus(BTreeMap<&'static str, gpui_kit::FocusHandle>);

impl gpui_kit::Global for PanelFocus {}

pub fn focus_with(id: &'static str, handle: gpui_kit::FocusHandle, cx: &mut App) {
    cx.default_global::<PanelFocus>().0.insert(id, handle);
}

/// The open panel, which stands in for the stage.
pub fn stage(lab: &Entity<Lab>, cx: &App) -> Option<AnyElement> {
    let lab = lab.read(cx);
    let running = lab.running.get(lab.open?)?;
    Some(running.view.clone().cached(StyleRefinement::default().size_full()).into_any_element())
}

/// A strip of buttons for the features that are on. Nothing at all while none is.
pub fn rail(lab: &Entity<Lab>, p: Palette, cx: &App) -> Option<AnyElement> {
    let this = lab.read(cx);
    if this.running.is_empty() {
        return None;
    }
    let buttons = FEATURES.iter().filter_map(|feature| {
        let running = this.running.get(feature.id)?;
        let (id, lab) = (feature.id, lab.clone());
        let badge = (running.badge)(cx).filter(|badge| badge.count > 0);
        let button = Button::new(id)
            .ghost()
            .small()
            .icon(Icon::empty().path(format!("icons/{}.svg", feature.icon)))
            .selected(this.open == Some(id))
            .tooltip(feature.name)
            .accessibility_label(feature.name)
            .on_click(move |_, window, cx| {
                lab.update(cx, |lab, cx| lab.toggle(id, window, cx));
            });
        Some(div().relative().flex_none().child(button).when_some(badge, |slot, badge| {
            slot.child(
                div()
                    .absolute()
                    .top(px(-4.))
                    .right(px(-5.))
                    .min_w(px(15.))
                    .h(px(15.))
                    .px(px(3.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(badge.tone.color(p))
                    .text_color(p.bg)
                    .text_size(px(10.))
                    .child(badge.count.min(99).to_string()),
            )
        }))
    });
    Some(
        v_flex()
            .id("lab-rail")
            .w(px(44.))
            .h_full()
            .flex_none()
            .items_center()
            .py_2()
            .gap_2()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(p.line)
            .bg(Palette::sheer(p.raised, cx))
            .children(buttons)
            .into_any_element(),
    )
}

/// The first nudge, with what the user can do about it.
pub fn nudges(lab: &Entity<Lab>, p: Palette, cx: &App) -> Option<AnyElement> {
    let this = lab.read(cx);
    let nudge = this.nudges.first()?.clone();
    let more = this.nudges.len() - 1;
    let state = this.state.clone();
    let (look, look_state) = (nudge.session.clone(), state.clone());
    let (dismissed, dismiss_lab) = (nudge.key.clone(), lab.clone());
    let suggestion = nudge.steer.clone().map(|text| {
        let (session, key, lab, sent) = (nudge.session.clone(), nudge.key.clone(), lab.clone(), text.clone());
        let send_state = state.clone();
        let send = Button::new("nudge-send").small().primary().label("Send to agent").on_click(move |_, _, cx| {
            send_state.update(cx, |state, cx| state.steer(&session, sent.to_string(), cx));
            lab.update(cx, |lab, cx| lab.dismiss(key.clone(), cx));
        });
        let (session, draft) = (nudge.session.clone(), text.clone());
        let edit = Button::new("nudge-edit").small().ghost().label("Edit first").on_click(move |_, _, cx| {
            state.update(cx, |state, cx| {
                state.open(session.clone(), cx);
                cx.emit(Signal::Ask(draft.clone()));
            });
        });
        (text, send, edit)
    });
    let (text, buttons) = match suggestion {
        Some((text, send, edit)) => (Some(text), vec![send, edit]),
        None => (None, Vec::new()),
    };
    Some(
        h_flex()
            .id("lab-nudge")
            .flex_none()
            .px_3()
            .py_2()
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .bg(p.lifted)
            .child(div().w(px(3.)).h(px(34.)).flex_none().rounded_full().bg(nudge.tone.color(p)))
            .child(v_flex().flex_1().min_w_0().child(div().text_sm().truncate().child(nudge.text)).children(text.map(
                |text| div().text_xs().text_color(p.muted).truncate().child(format!("Suggested message: {text}")),
            )))
            .when(more > 0, |bar| {
                bar.child(div().flex_none().text_xs().text_color(p.muted).child(format!("{more} more")))
            })
            .children(buttons)
            .child(
                Button::new("nudge-look")
                    .small()
                    .ghost()
                    .label("Look")
                    .on_click(move |_, _, cx| look_state.update(cx, |state, cx| state.open(look.clone(), cx))),
            )
            .child(
                Button::new("nudge-dismiss")
                    .small()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip("Dismiss")
                    .on_click(move |_, _, cx| dismiss_lab.update(cx, |lab, cx| lab.dismiss(dismissed.clone(), cx))),
            )
            .into_any_element(),
    )
}

/// The page in the settings with a switch for every feature.
pub fn settings_page(p: Palette, cx: &App) -> Div {
    let on = &Settings::get(cx).lab;
    let rows = FEATURES.iter().map(|feature| {
        let id = feature.id;
        let switch =
            Switch::new(id).checked(on.contains(id)).accessibility_label(feature.name).on_click(move |&on, _, cx| {
                Settings::change(cx, |settings| {
                    if on {
                        settings.lab.insert(id.to_owned());
                    } else {
                        settings.lab.remove(id);
                    }
                });
            });
        h_flex()
            .gap_3()
            .py_1()
            .child(switch)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(feature.name))
                    .child(div().text_sm().text_color(p.muted).child(feature.about)),
            )
            .children(gpui_kit::Keystroke::parse(feature.key).ok().map(Kbd::new))
    });
    v_flex()
        .gap_2()
        .pr_3()
        .pb_4()
        .child(
            div()
                .text_sm()
                .text_color(p.muted)
                .child("Features under trial. Each one adds a button beside the stage when it is on."),
        )
        .children(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_feature_has_its_own_id_and_a_working_shortcut() {
        let ids: HashSet<_> = FEATURES.iter().map(|feature| feature.id).collect();
        let keys: HashSet<_> = FEATURES.iter().map(|feature| feature.key).collect();
        assert_eq!((ids.len(), keys.len()), (FEATURES.len(), FEATURES.len()));
        for feature in FEATURES {
            assert!(gpui_kit::Keystroke::parse(feature.key).is_ok(), "{}", feature.key);
        }
    }
}
