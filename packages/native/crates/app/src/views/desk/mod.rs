//! The Reading tab: optional tools for judging code that agents wrote. Each tool has a switch in
//! the settings, and the tab only shows while at least one is on.

pub mod data;
pub mod parts;
pub mod tools;

use std::collections::HashMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Div, Entity, SharedString, Subscription, Window, div, px};

pub use data::Desk;
use data::{Load, Source};
use tools::{TOOLS, Tool};

use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;

/// The tools the user switched on, in list order.
fn enabled(cx: &App) -> Vec<&'static Tool> {
    let on = &Settings::get(cx).reading_tools;
    TOOLS.iter().copied().filter(|tool| on.contains(tool.id)).collect()
}

/// Whether the tab has anything to show.
pub fn wanted(cx: &App) -> bool {
    !enabled(cx).is_empty()
}

pub struct DeskView {
    desk: Entity<Desk>,
    tool: Option<&'static str>,
    /// Built when first opened, so a tool nobody opens costs nothing.
    views: HashMap<&'static str, AnyView>,
    _subscriptions: Vec<Subscription>,
}

impl DeskView {
    pub fn new(state: Entity<AppState>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let desk = cx.new(|cx| Desk::new(state, cx));
        let subscriptions = vec![cx.observe(&desk, |_, _, cx| cx.notify())];
        Self { desk, tool: None, views: HashMap::new(), _subscriptions: subscriptions }
    }

    fn bar(&self, tools: &[&'static Tool], current: &'static str, p: Palette, cx: &mut Context<Self>) -> Div {
        let source = self.desk.read(cx).source;
        let tabs = tools.iter().map(|tool| {
            let id = tool.id;
            Button::new(tool.name)
                .ghost()
                .xsmall()
                .label(tool.name)
                .tooltip(tool.line)
                .selected(id == current)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tool = Some(id);
                    cx.notify();
                }))
        });
        let sources = Source::ALL.map(|(value, label)| {
            Button::new(SharedString::from(format!("desk-{label}")))
                .ghost()
                .xsmall()
                .label(label)
                .selected(source == value)
                .on_click(
                    cx.listener(move |this, _, _, cx| this.desk.update(cx, |desk, cx| desk.set_source(value, cx))),
                )
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(p.line)
            .child(h_flex().gap_1().flex_wrap().children(tabs))
            .child(div().flex_1())
            .child(h_flex().gap_1().children(sources))
            .child(
                Button::new("desk-refresh")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Redo2)
                    .tooltip("Read the repository again")
                    .on_click(cx.listener(|this, _, _, cx| this.desk.update(cx, |desk, cx| desk.reload(cx)))),
            )
    }
}

impl Render for DeskView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let tools = enabled(cx);
        let Some(tool) = tools.iter().copied().find(|tool| Some(tool.id) == self.tool).or(tools.first().copied())
        else {
            return parts::message("No reading tool is on", "Turn one on in the settings, under Reading.", p);
        };
        let bar = self.bar(&tools, tool.id, p, cx);
        let (load, first) = {
            let desk = self.desk.read(cx);
            (desk.load.clone(), desk.git.is_none())
        };
        let body = match load {
            Load::Failed(why) => parts::message("Could not read the repository", why, p),
            Load::Waiting | Load::Loading if first => {
                parts::message("Reading the repository", "This takes a moment the first time.", p)
            }
            _ => {
                let desk = self.desk.clone();
                self.views.entry(tool.id).or_insert_with(|| (tool.open)(desk, window, cx)).clone().into_any_element()
            }
        };
        v_flex()
            .size_full()
            .child(bar)
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
            .into_any_element()
    }
}

/// The settings page: one switch per tool.
pub fn switches(p: Palette, cx: &App) -> Div {
    let on = Settings::get(cx).reading_tools.clone();
    v_flex()
        .gap_2()
        .pr_3()
        .pb_4()
        .child(
            div()
                .text_sm()
                .text_color(p.muted)
                .child("Tools for judging what agents changed. The Reading tab shows the ones that are on."),
        )
        .children(TOOLS.iter().map(|tool| {
            let id = tool.id;
            h_flex()
                .gap_3()
                .py_1()
                .child(Switch::new(id).checked(on.contains(id)).accessibility_label(tool.name).on_click(
                    move |&on, _, cx| {
                        Settings::change(cx, |s| {
                            if on {
                                s.reading_tools.insert(id.to_owned());
                            } else {
                                s.reading_tools.remove(id);
                            }
                        });
                    },
                ))
                .child(
                    v_flex()
                        .child(div().text_sm().child(tool.name))
                        .child(div().text_xs().text_color(p.muted).max_w(px(520.)).child(tool.line)),
                )
        }))
}
