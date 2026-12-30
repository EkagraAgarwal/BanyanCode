//! The panel that starts a parallel run: one task, and a model for each agent.

use banyan_client::ModelRef;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Role, SharedString, Window, div, px, uniform_list};

use crate::theme::Palette;
use crate::views::model_list;

use super::Fleet;
use super::race_view::LanePlan;

const FEWEST: usize = 2;
const MOST: usize = 5;
/// Height of one line in the model list.
const LINE: f32 = 28.0;
const LINES: f32 = 8.0;

/// "build" as a person would write it.
fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

impl Fleet {
    pub(super) fn race_panel(&mut self, p: Palette, playhead: bool, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_lane_plans(cx);
        let count = self.lane_plans.len();
        let rows: Vec<AnyElement> = (0..count).map(|ix| self.lane_row(p, ix, playhead, cx)).collect();
        let project = self.active_project(cx);
        let main_dir = self.main_dir_for(&project, cx);
        let missing = main_dir.is_none() && !self.is_demo(cx);
        let place = match &main_dir {
            Some(folder) => {
                format!("Each agent works in its own copy of {folder}. Nothing changes there until you merge.")
            }
            None if missing => "The main folder of this project was not found.".to_owned(),
            None => "In the demo the run is made up and changes nothing.".to_owned(),
        };
        let step = |id: &'static str, icon: IconName, tip: &'static str, off: bool| {
            Button::new(id).ghost().xsmall().icon(icon).tooltip(tip).disabled(off || playhead)
        };
        let counter = h_flex()
            .gap_1()
            .px_1()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .child(step("fleet-lane-minus", IconName::Minus, "Fewer agents", count <= FEWEST).on_click(cx.listener(
                |this, _, _, cx| {
                    this.lane_plans.pop();
                    this.lane_picking = this.lane_picking.filter(|ix| *ix < this.lane_plans.len());
                    this.refresh_lane_estimates(cx);
                    cx.notify();
                },
            )))
            .child(div().min_w(px(20.)).text_center().text_sm().child(count.to_string()))
            .child(step("fleet-lane-plus", IconName::Plus, "More agents", count >= MOST).on_click(cx.listener(
                |this, _, _, cx| {
                    let last = this.lane_plans.last();
                    let next = LanePlan {
                        model: last.and_then(|plan| plan.model.clone()),
                        agent: last.and_then(|plan| plan.agent.clone()),
                    };
                    this.lane_plans.push(next);
                    this.refresh_lane_estimates(cx);
                    cx.notify();
                },
            )));
        v_flex()
            .gap_3()
            .p_4()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .child(h_flex().justify_between().child(div().font_medium().child("New parallel run")).child(counter))
            .child(Input::new(&self.race_task))
            .child(v_flex().children(rows))
            .child(div().text_sm().text_color(if missing { p.amber } else { p.muted }).child(place))
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Button::new("fleet-race-start")
                            .primary()
                            .small()
                            .label(format!("Start {count} agents"))
                            .disabled(playhead || self.starting || missing)
                            .on_click(cx.listener(|this, _, window, cx| this.start_race(window, cx))),
                    )
                    .children(
                        self.lane_estimate_total.clone().map(|total| div().text_sm().text_color(p.muted).child(total)),
                    ),
            )
            .into_any_element()
    }

    fn lane_row(&mut self, p: Palette, ix: usize, playhead: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(plan) = self.lane_plans.get(ix) else { return div().into_any_element() };
        let state = self.state.read(cx);
        let store = &state.store;
        let model =
            plan.model.clone().or_else(|| state.active.as_ref().and_then(|id| store.session(id)?.info.model.clone()));
        let known = model.as_ref().and_then(|model| store.model(model));
        let name = match (&model, known) {
            (_, Some(known)) => known.name.clone(),
            (Some(model), None) => model.id.clone(),
            (None, None) => "Choose a model".to_owned(),
        };
        let levels: Vec<String> =
            known.map(|known| known.variants.iter().map(|variant| variant.id.clone()).collect()).unwrap_or_default();
        let level = model.as_ref().and_then(|model| model.variant.clone());
        let agents: Vec<String> = store
            .agents
            .iter()
            .filter(|agent| !agent.hidden && agent.mode != "subagent")
            .map(|agent| agent.id.clone())
            .collect();
        let agent = plan.agent.clone();
        let picking = self.lane_picking == Some(ix);
        let view = cx.entity().downgrade();
        let choose_model = Button::new(("fleet-lane-model", ix))
            .small()
            .label(name)
            .dropdown_caret(true)
            .tooltip("Choose the model")
            .selected(picking)
            .disabled(playhead)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.lane_picking = (!picking).then_some(ix);
                this.lane_search.update(cx, |search, cx| {
                    search.set_value("", window, cx);
                    search.focus(window, cx);
                });
                cx.notify();
            }));
        let choose_level = (!levels.is_empty()).then(|| {
            let view = view.clone();
            Button::new(("fleet-lane-level", ix))
                .ghost()
                .small()
                .label(level.as_deref().map_or_else(|| "Default".to_owned(), capital))
                .dropdown_caret(true)
                .tooltip("How long it thinks")
                .disabled(playhead)
                .dropdown_menu(move |menu: PopupMenu, _, _| {
                    levels.iter().fold(menu, |menu, known| {
                        let (view, chosen) = (view.clone(), known.clone());
                        menu.item(PopupMenuItem::new(capital(known)).checked(level.as_ref() == Some(known)).on_click(
                            move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    let model = this
                                        .lane_model(ix, cx)
                                        .map(|model| ModelRef { variant: Some(chosen.clone()), ..model });
                                    this.set_lane_model(ix, model, cx);
                                })
                                .ok();
                            },
                        ))
                    })
                })
        });
        let choose_agent = (!agents.is_empty()).then(|| {
            Button::new(("fleet-lane-agent", ix))
                .ghost()
                .small()
                .label(agent.as_deref().map_or_else(|| "Default agent".to_owned(), capital))
                .dropdown_caret(true)
                .tooltip("Choose the agent")
                .disabled(playhead)
                .dropdown_menu(move |menu: PopupMenu, _, _| {
                    agents.iter().fold(menu, |menu, known| {
                        let (view, chosen) = (view.clone(), known.clone());
                        menu.item(PopupMenuItem::new(capital(known)).checked(agent.as_ref() == Some(known)).on_click(
                            move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    if let Some(plan) = this.lane_plans.get_mut(ix) {
                                        plan.agent = Some(chosen.clone());
                                    }
                                    cx.notify();
                                })
                                .ok();
                            },
                        ))
                    })
                })
        });
        let cost = self.lane_estimate_lines.get(ix).cloned().map(|(text, why)| {
            div()
                .id(("fleet-lane-cost", ix))
                .flex_1()
                .min_w(px(110.))
                .text_right()
                .text_sm()
                .text_color(p.muted)
                .child(text)
                .tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))
        });
        v_flex()
            .py_2()
            .gap_2()
            .border_t_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(div().w(px(16.)).flex_none().text_sm().text_color(p.muted).child((ix + 1).to_string()))
                    .child(choose_model)
                    .children(choose_level)
                    .children(choose_agent)
                    .children(cost),
            )
            .when(picking, |row| row.child(self.model_picker(p, ix, cx)))
            .into_any_element()
    }

    fn model_picker(&self, p: Palette, lane: usize, cx: &mut Context<Self>) -> AnyElement {
        let query = self.lane_search.read(cx).value();
        let rows = model_list::rows(self.state.read(cx), &query);
        let current = self.lane_model(lane, cx);
        let count = rows.len();
        let list = if count == 0 {
            div().px_2().py_1().text_sm().text_color(p.muted).child("No model has that name.").into_any_element()
        } else {
            let view = cx.entity().downgrade();
            uniform_list("fleet-lane-models", count, move |range, _: &mut Window, _| {
                rows[range.clone()]
                    .iter()
                    .zip(range)
                    .map(|(row, at)| {
                        let line = h_flex().id(at).h(px(LINE)).px_2().gap_2().rounded(p.corners.normal);
                        let Some(model) = row.model.clone() else {
                            return line.text_xs().text_color(p.faint).child(row.label.clone());
                        };
                        let here = current.as_ref().is_some_and(|c| c.id == model.id && c.provider == model.provider);
                        let view = view.clone();
                        line.role(Role::Button)
                            .aria_label(SharedString::from(row.label.clone()))
                            .aria_selected(here)
                            .tab_index(0)
                            .focus_visible(|line| line.bg(p.lifted))
                            .text_sm()
                            .cursor_pointer()
                            .when(here, |line| line.bg(p.lifted))
                            .hover(|line| line.bg(p.lifted))
                            .child(div().flex_1().min_w_0().truncate().child(row.label.clone()))
                            .child(div().flex_none().text_xs().text_color(p.faint).child(row.detail.clone()))
                            .on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    this.lane_picking = None;
                                    this.set_lane_model(lane, Some(model.clone()), cx);
                                })
                                .ok();
                            })
                    })
                    .collect::<Vec<_>>()
            })
            .h(px((count as f32).min(LINES) * LINE))
            .into_any_element()
        };
        v_flex()
            .gap_1()
            .p_2()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line)
            .bg(p.bg)
            .child(Input::new(&self.lane_search).small())
            .child(list)
            .into_any_element()
    }

    /// The model this agent will use: its own choice, or the one of the open session.
    fn lane_model(&self, lane: usize, cx: &Context<Self>) -> Option<ModelRef> {
        let state = self.state.read(cx);
        let own = self.lane_plans.get(lane)?.model.clone();
        own.or_else(|| state.store.session(state.active.as_ref()?)?.info.model.clone())
    }

    fn set_lane_model(&mut self, lane: usize, model: Option<ModelRef>, cx: &mut Context<Self>) {
        if let Some(plan) = self.lane_plans.get_mut(lane) {
            plan.model = model;
        }
        self.refresh_lane_estimates(cx);
        cx.notify();
    }
}
