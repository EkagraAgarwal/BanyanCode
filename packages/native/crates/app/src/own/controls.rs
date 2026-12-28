//! The control that changes one setting, for screens that list settings from [`super::knobs`].
#![allow(dead_code)]

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IndexPath, Selectable, Sizable, WindowExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div, px};
use serde_json::{Value, json};

use super::knobs::{self, KNOBS, Kind, Knob};
use crate::settings::Settings;
use crate::theme::{Palette, SCHEMES};

const SYSTEM_FONT: &str = "System font";

type FontSelect = Entity<SelectState<SearchableVec<SharedString>>>;

/// The parts that keep state between paints: one slider per number and one list per font.
pub struct Controls {
    sliders: Vec<(&'static str, Entity<SliderState>)>,
    fonts: Vec<(&'static str, FontSelect)>,
    _subscriptions: Vec<Subscription>,
}

pub fn store(path: &'static str, value: Value, cx: &mut App) {
    Settings::change(cx, |settings| {
        knobs::put(settings, path, value);
    });
}

/// The value after the shown one, for keys. Numbers have no next.
pub fn next(knob: &Knob, settings: &Settings) -> Option<Value> {
    let tree = knobs::tree(settings);
    let value = knobs::at(&tree, knob.path)?;
    let after = |ids: Vec<String>| {
        let at = ids.iter().position(|id| Some(id.as_str()) == value.as_str()).map_or(0, |at| at + 1);
        ids.get(at % ids.len().max(1)).map(|id| json!(id))
    };
    match knob.kind {
        Kind::Switch => Some(json!(!value.as_bool()?)),
        Kind::Choice(choices) => after(choices.iter().map(|(id, _)| (*id).to_owned()).collect()),
        Kind::Scheme => after(schemes(settings).into_iter().map(|(id, _)| id).collect()),
        Kind::Range(_) | Kind::Font => None,
    }
}

fn schemes(settings: &Settings) -> Vec<(String, SharedString)> {
    SCHEMES
        .iter()
        .map(|scheme| (scheme.id.to_owned(), scheme.name.into()))
        .chain(settings.custom_schemes.iter().map(|own| (own.id(), own.name.clone().into())))
        .collect()
}

/// Opens a screen of its own, replacing any other.
pub fn show<V: Render>(
    title: &'static str,
    wide: f32,
    tall: f32,
    view: Entity<V>,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let size = window.viewport_size();
        let height = (size.height - px(150.)).max(px(300.)).min(px(tall));
        dialog
            .title(title)
            // Enter belongs to the fields inside. It would close the screen otherwise.
            .on_ok(|_, _, _| false)
            .w((size.width - px(48.)).min(px(wide)))
            .margin_top(((size.height - height - px(90.)) / 2.).max(px(12.)))
            .child(div().h(height).child(view.clone()))
    });
}

impl Controls {
    pub fn new<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Self {
        let tree = knobs::tree(Settings::get(cx));
        let mut subscriptions = Vec::new();
        let mut names: Vec<SharedString> = vec![SYSTEM_FONT.into()];
        names.extend(
            cx.text_system().all_font_names().into_iter().filter(|name| !name.starts_with('.')).map(SharedString::from),
        );
        let (mut sliders, mut fonts) = (Vec::new(), Vec::new());
        for knob in KNOBS {
            let (path, value) = (knob.path, knobs::at(&tree, knob.path).cloned().unwrap_or_default());
            match knob.kind {
                Kind::Range(range) => {
                    let value = value.as_f64().unwrap_or_default() as f32;
                    let slider = cx.new(|_| {
                        SliderState::new().min(range.min).max(range.max).step(range.step).default_value(value)
                    });
                    subscriptions.push(cx.subscribe(&slider, move |_, _, event: &SliderEvent, cx| {
                        let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                        store(path, json!(value.start()), cx);
                    }));
                    sliders.push((path, slider));
                }
                Kind::Font => {
                    let at = names.iter().position(|name| Some(name.as_ref()) == value.as_str()).unwrap_or(0);
                    let list = SearchableVec::new(names.clone());
                    let select = cx.new(|cx| {
                        SelectState::new(list, Some(IndexPath::default().row(at)), window, cx).searchable(true)
                    });
                    subscriptions.push(cx.subscribe(&select, move |_, _, SelectEvent::Confirm(value), cx| {
                        let name = value.as_ref().filter(|name| name.as_ref() != SYSTEM_FONT);
                        store(path, json!(name.map_or("", |name| name.as_ref())), cx);
                    }));
                    fonts.push((path, select));
                }
                Kind::Switch | Kind::Choice(_) | Kind::Scheme => {}
            }
        }
        Self { sliders, fonts, _subscriptions: subscriptions }
    }

    /// Brings sliders and lists up to date after a change made elsewhere. Call it when settings change.
    pub fn sync(&self, window: &mut Window, cx: &mut App) {
        let tree = knobs::tree(Settings::get(cx));
        for (path, slider) in &self.sliders {
            let Some(value) = knobs::at(&tree, path).and_then(Value::as_f64) else { continue };
            let value = value as f32;
            if (slider.read(cx).value().start() - value).abs() > f32::EPSILON {
                slider.update(cx, |slider, cx| slider.set_value(value, window, cx));
            }
        }
        for (path, select) in &self.fonts {
            let name = knobs::at(&tree, path).and_then(Value::as_str).filter(|name| !name.is_empty());
            let name = SharedString::from(name.unwrap_or(SYSTEM_FONT).to_owned());
            if select.read(cx).selected_value() != Some(&name) {
                select.update(cx, |select, cx| select.set_selected_value(&name, window, cx));
            }
        }
    }

    pub fn control(&self, knob: &'static Knob, settings: &Settings, p: Palette) -> AnyElement {
        let tree = knobs::tree(settings);
        let value = knobs::at(&tree, knob.path).cloned().unwrap_or_default();
        let (path, label) = (knob.path, knob.label);
        let shown = knob.kind.show(&value);
        match knob.kind {
            Kind::Switch => Switch::new(SharedString::from(format!("knob-{path}")))
                .checked(value.as_bool().unwrap_or_default())
                .accessibility_label(label)
                .on_click(move |&on, _, cx| store(path, json!(on), cx))
                .into_any_element(),
            Kind::Choice(choices) if choices.len() <= 3 => h_flex()
                .gap(px(2.))
                .children(choices.iter().map(|&(id, name)| {
                    let active = value.as_str() == Some(id);
                    let button = Button::new(SharedString::from(format!("knob-{path}-{id}")))
                        .small()
                        .label(name)
                        .accessibility_label(SharedString::from(format!("{label}: {name}")))
                        .selected(active)
                        .on_click(move |_, _, cx| store(path, json!(id), cx));
                    if active { button } else { button.ghost() }
                }))
                .into_any_element(),
            Kind::Choice(choices) => {
                let items = choices.iter().map(|&(id, name)| (id.to_owned(), name.into())).collect();
                menu(knob, shown, value, items)
            }
            Kind::Scheme => menu(knob, shown, value, schemes(settings)),
            Kind::Range(_) => {
                let slider = self.sliders.iter().find(|(known, _)| *known == path).map(|(_, slider)| slider);
                h_flex()
                    .gap_3()
                    .child(div().w(px(56.)).text_sm().text_right().text_color(p.muted).child(shown))
                    .children(slider.map(|slider| {
                        div().w(px(150.)).flex_none().child(Slider::new(slider).accessibility_label(label))
                    }))
                    .into_any_element()
            }
            Kind::Font => {
                let select = self.fonts.iter().find(|(known, _)| *known == path).map(|(_, select)| select);
                div()
                    .w(px(190.))
                    .children(select.map(|select| Select::new(select).small().accessibility_label(label)))
                    .into_any_element()
            }
        }
    }
}

fn menu(knob: &'static Knob, shown: String, value: Value, items: Vec<(String, SharedString)>) -> AnyElement {
    let path = knob.path;
    Button::new(SharedString::from(format!("knob-{path}")))
        .small()
        .label(shown.clone())
        .dropdown_caret(true)
        .accessibility_label(SharedString::from(format!("{}: {shown}", knob.label)))
        .dropdown_menu(move |menu, _, _| {
            items.iter().fold(menu.min_w(px(160.)), |menu, (id, name)| {
                let (id, active) = (id.clone(), value.as_str() == Some(id.as_str()));
                menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(active)
                        .on_click(move |_, _, cx| store(path, json!(id), cx)),
                )
            })
        })
        .into_any_element()
}
