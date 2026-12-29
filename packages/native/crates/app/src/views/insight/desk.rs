//! The stage that holds the lenses: tabs on top, the chosen lens below.

use std::collections::HashSet;

use banyan_client::{Change, Id};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ElementExt, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Div, Entity, Role, Subscription, TestSupportExt, Window, div, px};

use super::{LENSES, Lens, kit};
use crate::settings::Settings;
use crate::state::{AppState, Signal, Stage};
use crate::theme::Palette;

pub fn any_on(cx: &App) -> bool {
    enabled(cx).next().is_some()
}

fn enabled(cx: &App) -> impl Iterator<Item = &'static Lens> + use<> {
    let on = Settings::get(cx).insight.clone();
    LENSES.iter().filter(move |lens| on.contains(lens.id))
}

/// One switch per lens, for the settings window.
pub fn switches(p: Palette, cx: &App) -> Div {
    let on = &Settings::get(cx).insight;
    let all = LENSES.iter().all(|lens| on.contains(lens.id));
    v_flex()
        .gap_2()
        .child(h_flex().pt_2().justify_between().child(kit::title("Insight lenses", p)).child(
            Button::new("insight-all").small().label(if all { "Turn all off" } else { "Turn all on" }).on_click(
                move |_, _, cx| {
                    Settings::change(cx, |s| {
                        for lens in LENSES {
                            set(s, lens.id, !all);
                        }
                    });
                },
            ),
        ))
        .child(kit::note("Each one you turn on is a tab on the Insight stage. They only read sessions.", p))
        .children(LENSES.iter().map(|lens| {
            h_flex()
                .gap_3()
                .py_1()
                .child(
                    Switch::new(lens.id)
                        .checked(on.contains(lens.id))
                        .accessibility_label(lens.name)
                        .on_click(move |&on, _, cx| Settings::change(cx, |s| set(s, lens.id, on))),
                )
                .child(v_flex().min_w_0().child(div().text_sm().child(lens.name)).child(kit::note(lens.about, p)))
        }))
}

fn set(settings: &mut Settings, id: &str, on: bool) {
    if on {
        settings.insight.insert(id.to_owned());
    } else {
        settings.insight.remove(id);
    }
}

pub struct Desk {
    state: Entity<AppState>,
    /// The lens on show. Only this one works; the others are built again when chosen.
    current: Option<(&'static str, AnyView)>,
    /// Sessions whose older messages are being fetched to the end.
    filling: HashSet<Id>,
    /// The panel is too narrow for the tabs, so one menu button stands in for them.
    narrow: bool,
    _subscriptions: Vec<Subscription>,
}

impl Desk {
    pub fn new(state: Entity<AppState>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&state, |this, state, signal, cx| match signal {
                Signal::Store(Change::Transcript(id)) => {
                    this.fill(id.clone(), cx);
                    cx.notify();
                }
                Signal::Stage if state.read(cx).stage != Stage::Insight => this.current = None,
                Signal::Active => {
                    this.filling.clear();
                    cx.notify();
                }
                _ => {}
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        Self { state, current: None, filling: HashSet::new(), narrow: false, _subscriptions: subscriptions }
    }

    fn choose(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lens) = LENSES.iter().find(|lens| lens.id == id) else { return };
        if self.current.as_ref().is_some_and(|(current, _)| *current == id) {
            return;
        }
        self.current = Some((id, (lens.build)(self.state.clone(), window, cx)));
        if Settings::get(cx).insight_open != id {
            Settings::change(cx, |s| s.insight_open = id.to_owned());
        }
        cx.notify();
    }

    fn partial(&self, cx: &App) -> Vec<Id> {
        let state = self.state.read(cx);
        let older = |id: &Id| state.store.transcript(id).is_some_and(|transcript| transcript.older.is_some());
        state.family().into_iter().filter(older).collect()
    }

    fn fill_all(&mut self, cx: &mut Context<Self>) {
        for id in self.partial(cx) {
            self.filling.insert(id.clone());
            self.fill(id, cx);
        }
        cx.notify();
    }

    /// Asks for the next older page of a session until none is left.
    fn fill(&mut self, id: Id, cx: &mut Context<Self>) {
        if !self.filling.contains(&id) {
            return;
        }
        let state = self.state.clone();
        cx.defer(move |cx| state.update(cx, |state, cx| state.load_older(&id, cx)));
    }
}

impl Render for Desk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let lenses: Vec<_> = enabled(cx).collect();
        let shown = self.current.as_ref().map(|(id, _)| *id).filter(|id| lenses.iter().any(|lens| lens.id == *id));
        if shown.is_none() {
            let last = &Settings::get(cx).insight_open;
            let next = lenses.iter().find(|lens| lens.id == last).or(lenses.first()).copied();
            self.current = next.map(|lens| (lens.id, (lens.build)(self.state.clone(), window, cx)));
        }
        let Some((current, view)) = self.current.clone() else {
            return kit::empty("No lens is on. Turn one on in Settings, under Behaviour.", p).into_any_element();
        };
        let partial = self.partial(cx).len();
        let filling = partial > 0 && !self.filling.is_empty();
        let tray = if self.narrow {
            let name = lenses.iter().find(|lens| lens.id == current).map_or("", |lens| lens.name);
            let view = cx.weak_entity();
            h_flex().flex_none().gap_1().px_3().pb_2().border_b_1().border_color(p.line).child(
                Button::new("insight-view-menu")
                    .small()
                    .label(name)
                    .dropdown_caret(true)
                    .accessibility_label(format!("Insight view: {name}"))
                    .tooltip("Choose a view")
                    .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                        menu = menu.scrollable(true);
                        for lens in &lenses {
                            let (view, id) = (view.clone(), lens.id);
                            menu = menu.item(PopupMenuItem::new(lens.name).checked(id == current).on_click(
                                move |_, window, cx| {
                                    view.update(cx, |this, cx| this.choose(id, window, cx)).ok();
                                },
                            ));
                        }
                        menu
                    }),
            )
        } else {
            let tabs = lenses.into_iter().map(|lens| {
                let active = lens.id == current;
                div()
                    .id(lens.id)
                    .test_support()
                    .role(Role::Tab)
                    .aria_label(lens.name)
                    .aria_selected(active)
                    .tab_index(0)
                    .px_2()
                    .h(px(26.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .rounded(px(6.))
                    .text_sm()
                    .cursor_pointer()
                    .text_color(if active { p.text } else { p.muted })
                    .when(active, |tab| tab.bg(p.lifted))
                    .hover(|tab| tab.text_color(p.text))
                    .child(lens.name)
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(lens.id, window, cx)))
            });
            h_flex().flex_none().flex_wrap().gap_1().px_3().pb_2().border_b_1().border_color(p.line).children(tabs)
        };
        let thisview = cx.weak_entity();
        v_flex()
            .size_full()
            .on_prepaint(move |bounds, _, cx| {
                let narrow = f32::from(bounds.size.width) <= 450.0;
                thisview
                    .update(cx, |this, cx| {
                        if this.narrow != narrow {
                            this.narrow = narrow;
                            cx.notify();
                        }
                    })
                    .ok();
            })
            .child(tray)
            .when(partial > 0, |desk| {
                let text = if filling { "Loading older steps." } else { "Older steps of this session are not loaded." };
                desk.child(
                    h_flex()
                        .flex_none()
                        .px_4()
                        .py_1()
                        .gap_3()
                        .bg(p.lifted)
                        .text_sm()
                        .child(div().flex_1().child(text))
                        .when(!filling, |bar| {
                            bar.child(
                                Button::new("insight-fill")
                                    .small()
                                    .label("Load all")
                                    .on_click(cx.listener(|this, _, _, cx| this.fill_all(cx))),
                            )
                        }),
                )
            })
            .child(div().flex_1().min_h_0().child(view))
            .into_any_element()
    }
}
