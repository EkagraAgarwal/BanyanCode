//! The race board: lane cards, the start panel, compare and merge preview.

use std::hash::{Hash, Hasher};

use banyan_client::model::*;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Disableable, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, div, px};

use crate::theme::Palette;

use super::compare;
use super::race;
use super::race_view::{DemoLaneView, LanePlan, MergePreview, RaceView};
use super::short_model;
use super::{Fleet, card};

/// What one lane is expected to cost, as worked out when the lanes change.
enum LaneCost {
    Free,
    Known(banyan_client::estimate::Range),
    // A rough range's numbers are never shown, only that it is a guess.
    Rough,
    Unknown,
}

fn agents_label(count: usize) -> String {
    if count == 1 { "1 agent".to_owned() } else { format!("{count} agents") }
}

fn lane_cost_line(cost: &LaneCost) -> String {
    match cost {
        LaneCost::Free => "No cost".to_owned(),
        LaneCost::Known(range) => {
            format!("About ${:.2} to ${:.2}, from {} earlier runs", range.low, range.high, range.from)
        }
        LaneCost::Rough => "A rough guess from other models".to_owned(),
        LaneCost::Unknown => "No earlier runs to estimate from".to_owned(),
    }
}

/// The words above the Start button, summed from the lane ranges.
///
/// A lane with no estimate keeps the total from being said at all, because a
/// partial sum would read as the whole run's cost. A rough lane makes the
/// whole total a rough guess, so no numbers are shown for it.
fn lane_cost_total(costs: &[LaneCost]) -> Option<String> {
    if costs.is_empty() || costs.iter().any(|cost| matches!(cost, LaneCost::Unknown)) {
        return None;
    }
    if costs.iter().all(|cost| matches!(cost, LaneCost::Free)) {
        return Some(format!("No cost for {}", agents_label(costs.len())));
    }
    if costs.iter().any(|cost| matches!(cost, LaneCost::Rough)) {
        return Some("A rough guess from other models".to_owned());
    }
    let (mut low, mut high) = (0.0, 0.0);
    for cost in costs {
        if let LaneCost::Known(range) = cost {
            low += range.low;
            high += range.high;
        }
    }
    Some(format!("Likely ${low:.2} to ${high:.2} for {}", agents_label(costs.len())))
}

impl Fleet {
    pub(super) fn race_button(&mut self, _p: Palette, playhead: bool, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        Button::new("fleet-start-race")
            .primary()
            .small()
            .label(if self.race_panel_open { "Close" } else { "New parallel run" })
            .disabled(playhead)
            .tooltip("Give one task to several agents and keep the best result")
            .on_click(cx.listener(|this, _, _, cx| {
                this.ensure_lane_plans(cx);
                this.race_panel_open = !this.race_panel_open;
                if this.race_panel_open {
                    this.refresh_lane_estimates(cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// Works out the likely cost words for the lanes as they stand now.
    ///
    /// Called when the lanes change and when the store changes behind the
    /// open panel, never from drawing the panel. A stamp over the finished
    /// priced sessions and the catalog prices keeps a store event that
    /// changed neither from redoing the arithmetic.
    pub(super) fn refresh_lane_estimates(&mut self, cx: &mut Context<Self>) {
        if self.lane_plans.is_empty() {
            self.lane_estimate_lines.clear();
            self.lane_estimate_total = None;
            self.lane_estimate_models.clear();
            self.lane_estimate_stamp = 0;
            return;
        }
        let (effective, stamp) = {
            let state = self.state.read(cx);
            let store = &state.store;
            let active_model =
                state.active.as_ref().and_then(|id| store.session(id)).and_then(|known| known.info.model.clone());
            let effective: Vec<Option<ModelRef>> =
                self.lane_plans.iter().map(|plan| plan.model.clone().or_else(|| active_model.clone())).collect();
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            effective.hash(&mut hasher);
            for known in store.sessions.values() {
                let info = &known.info;
                // The same finished-and-priced test the estimate itself uses,
                // so a live cost still growing does not stir the panel.
                if info.cost.is_finite() && info.cost > 0.0 && (info.outcome.is_some() || info.time.idle.is_some()) {
                    info.cost.to_bits().hash(&mut hasher);
                    info.time.updated.to_bits().hash(&mut hasher);
                    info.model.hash(&mut hasher);
                }
            }
            for listed in &store.models {
                listed.id.hash(&mut hasher);
                listed.provider.hash(&mut hasher);
                for cost in &listed.cost {
                    cost.input.to_bits().hash(&mut hasher);
                    cost.output.to_bits().hash(&mut hasher);
                }
            }
            (effective, hasher.finish())
        };
        if stamp == self.lane_estimate_stamp
            && effective == self.lane_estimate_models
            && self.lane_estimate_lines.len() == self.lane_plans.len()
        {
            return;
        }
        let (lines, total) = {
            let state = self.state.read(cx);
            let store = &state.store;
            let mut costs: Vec<LaneCost> = Vec::with_capacity(effective.len());
            for model in &effective {
                let cost = match model {
                    Some(model) if banyan_client::estimate::is_free(&store.models, model) => LaneCost::Free,
                    Some(model) => match banyan_client::estimate::estimate_for_store(store, Some(model)) {
                        Some(range) if range.rough => LaneCost::Rough,
                        Some(range) => LaneCost::Known(range),
                        None => LaneCost::Unknown,
                    },
                    None => LaneCost::Unknown,
                };
                costs.push(cost);
            }
            let lines: Vec<String> = costs.iter().map(lane_cost_line).collect();
            (lines, lane_cost_total(&costs))
        };
        self.lane_estimate_lines = lines;
        self.lane_estimate_total = total;
        self.lane_estimate_models = effective;
        self.lane_estimate_stamp = stamp;
    }

    pub(super) fn race_panel(&mut self, p: Palette, playhead: bool, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        self.ensure_lane_plans(cx);
        let count = self.lane_plans.len();
        let demo = self.is_demo(cx);
        let default_model = {
            let state = self.state.read(cx);
            state
                .active
                .as_ref()
                .and_then(|id| state.store.session(id))
                .and_then(|known| known.info.model.clone())
                .map(|model| model.label())
                .unwrap_or_default()
        };
        let mut rows = v_flex().gap_2();
        for (ix, plan) in self.lane_plans.iter().enumerate() {
            let model_text =
                plan.model.as_ref().map(ModelRef::label).filter(|label| !label.is_empty()).unwrap_or_else(|| {
                    if default_model.is_empty() { "Session model".to_owned() } else { default_model.clone() }
                });
            let agent_text = plan.agent.clone().unwrap_or_else(|| "Default agent".to_owned());
            let estimate_line = self.lane_estimate_lines.get(ix).cloned();
            let row = h_flex()
                .gap_2()
                .items_center()
                .child(div().w(px(64.)).flex_none().text_sm().text_color(p.muted).child(format!("Lane {}", ix + 1)))
                .child(
                    Button::new(format!("fleet-lane-model-{ix}"))
                        .ghost()
                        .small()
                        .label(format!("Model: {}", short_model(&model_text)))
                        .tooltip(model_text.clone())
                        .disabled(playhead || demo)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cycle_model(ix, cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                )
                .child(
                    Button::new(format!("fleet-lane-agent-{ix}"))
                        .ghost()
                        .small()
                        .label(format!("Agent: {agent_text}"))
                        .disabled(playhead || demo)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cycle_agent(ix, cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                )
                .child(div().text_xs().text_color(p.faint).child("new folder"));
            let mut lane_view = v_flex().gap_1().child(row);
            if let Some(line) = estimate_line {
                lane_view = lane_view.child(div().pl(px(72.)).text_xs().text_color(p.muted).child(line));
            }
            rows = rows.child(lane_view);
        }
        let project = self.active_project(cx);
        let main_dir = self.main_dir_for(&project, cx);
        let main_missing = !demo && main_dir.is_none();
        let main_text = main_dir.clone().unwrap_or_else(|| "Main folder not found for this project.".to_owned());
        let main_color = if main_dir.is_some() { p.muted } else { p.amber };
        let mut note = format!("This will start {count} sessions, one in its own folder.");
        if demo {
            note.push_str(" Demo mode: the run is a local simulation.");
        }
        v_flex()
            .gap_3()
            .p_4()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .child(div().font_medium().child("New parallel run"))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().text_color(p.muted).child("Task"))
                    .child(Input::new(&self.race_task.clone())),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().text_color(p.muted).child("Main folder"))
                    .child(div().text_sm().text_color(main_color).truncate().child(main_text)),
            )
            .child(rows)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("fleet-lane-minus")
                            .ghost()
                            .small()
                            .label("Fewer lanes")
                            .disabled(playhead || count <= 2)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.lane_plans.len() > 2 {
                                    this.lane_plans.pop();
                                    this.refresh_lane_estimates(cx);
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    )
                    .child(div().text_sm().child(format!("{count} lanes")))
                    .child(
                        Button::new("fleet-lane-plus")
                            .ghost()
                            .small()
                            .label("More lanes")
                            .disabled(playhead || count >= 5)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.lane_plans.len() < 5 {
                                    let next = match this.lane_plans.last() {
                                        Some(plan) => LanePlan { model: plan.model.clone(), agent: plan.agent.clone() },
                                        None => LanePlan { model: None, agent: None },
                                    };
                                    this.lane_plans.push(next);
                                    this.refresh_lane_estimates(cx);
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    ),
            )
            .child(div().text_sm().text_color(p.muted).child(note))
            .when_some(self.lane_estimate_total.clone(), |view, total| {
                view.child(div().text_sm().text_color(p.muted).child(total))
            })
            .child(
                h_flex().gap_2().child(
                    Button::new("fleet-race-start")
                        .primary()
                        .small()
                        .label(format!("Start with {count} lanes"))
                        .tooltip(if main_missing {
                            "Main folder not found for this project"
                        } else {
                            "Start one session per lane, each in its own folder"
                        })
                        .disabled(playhead || self.starting || main_missing)
                        .on_click(cx.listener(|this, _, window, cx| this.start_race(window, cx)))
                        .into_any_element(),
                ),
            )
            .into_any_element()
    }

    pub(super) fn race_board(
        &mut self,
        p: Palette,
        view: &RaceView,
        playhead: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let race_id = view.id.clone();
        let comparing = self.compare_race.as_deref() == Some(view.id.as_str());
        let mut lanes_row = h_flex().gap_3().flex_wrap().items_start();
        for lane in &view.lanes {
            let session = lane.session.clone();
            let dir = lane.dir.clone();
            let checks_session = session.clone();
            let checks_dir = dir.clone();
            let pick_session = session.clone();
            let pick_race = race_id.clone();
            let mut card_view = v_flex()
                .gap_2()
                .w(px(300.))
                .flex_none()
                .p_3()
                .rounded(p.corners.large)
                .border_1()
                .border_color(if lane.is_winner { p.lime } else { p.line })
                .bg(p.raised)
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().font_medium().child(format!("Lane {}", lane.lane)))
                        .when(lane.is_winner, |row| row.child(div().text_xs().text_color(p.lime).child("Winner"))),
                );
            let mut byline = lane.words.clone();
            if !lane.model_label.is_empty() {
                byline.push_str(&format!(" \u{b7} {}", short_model(&lane.model_label)));
            }
            if !lane.agent_label.is_empty() {
                byline.push_str(&format!(" \u{b7} {}", lane.agent_label));
            }
            card_view = card_view.child(
                div()
                    .text_sm()
                    .text_color(if lane.error.is_some() { p.coral } else { p.text })
                    .truncate()
                    .child(byline),
            );
            for line in &lane.tail {
                card_view = card_view.child(div().text_sm().text_color(p.muted).truncate().child(line.clone()));
            }
            let files_line = if lane.folder_gone {
                format!(
                    "Its folder is gone \u{b7} {} \u{b7} {}",
                    card::duration(lane.elapsed_ms),
                    card::money(lane.cost)
                )
            } else if lane.has_diff {
                format!(
                    "+{} -{} \u{b7} {} \u{b7} {}",
                    lane.diff.0,
                    lane.diff.1,
                    card::duration(lane.elapsed_ms),
                    card::money(lane.cost)
                )
            } else {
                format!(
                    "Files not loaded yet \u{b7} {} \u{b7} {}",
                    card::duration(lane.elapsed_ms),
                    card::money(lane.cost)
                )
            };
            card_view = card_view
                .child(div().text_xs().text_color(if lane.folder_gone { p.amber } else { p.muted }).child(files_line));
            if !lane.dir.is_empty() {
                card_view = card_view.child(div().text_xs().text_color(p.faint).truncate().child(lane.dir.clone()));
            }
            let checks_text = match (&lane.checks, lane.checks_running) {
                (_, true) => "Running checks".to_owned(),
                (Some(text), false) => text.clone(),
                (None, false) => "Checks not run".to_owned(),
            };
            card_view = card_view.child(div().text_sm().text_color(p.muted).child(checks_text));
            let mut buttons = h_flex().gap_2().flex_wrap();
            buttons = buttons.child(
                Button::new(format!("fleet-checks-{}-{}", view.id, lane.lane))
                    .ghost()
                    .small()
                    .label("Run checks")
                    .disabled(playhead || session.is_none() || dir.is_empty() || lane.checks_running)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let (Some(session), dir) = (&checks_session, &checks_dir) {
                            this.run_checks(session.clone(), dir.clone(), cx);
                        }
                    }))
                    .into_any_element(),
            );
            buttons = buttons.child(
                Button::new(format!("fleet-pick-{}-{}", view.id, lane.lane))
                    .small()
                    .label(if lane.is_winner { "Winner" } else { "Pick winner" })
                    .selected(lane.is_winner)
                    .disabled(playhead || session.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(session) = &pick_session {
                            this.winners.insert(pick_race.clone(), session.clone());
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
            );
            if let Some(session_id) = &session {
                let chat_id = session_id.clone();
                buttons = buttons.child(
                    Button::new(format!("fleet-race-open-{}-{}", view.id, lane.lane))
                        .ghost()
                        .small()
                        .label("Open chat")
                        .disabled(playhead)
                        .on_click(cx.listener(move |this, _, _, cx| this.open_chat(&chat_id, cx)))
                        .into_any_element(),
                );
            }
            card_view = card_view.child(buttons);
            lanes_row = lanes_row.child(card_view);
        }
        let merge_race = race_id.clone();
        let remove_race = race_id.clone();
        let mut board = v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(div().font_medium().child(format!("Parallel run {}", view.id)))
                    .when(!view.task.is_empty(), |row| {
                        row.child(
                            div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(view.task.clone()),
                        )
                    })
                    .child(
                        Button::new(format!("fleet-compare-{}", view.id))
                            .ghost()
                            .small()
                            .label("Compare")
                            .selected(comparing)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let opening = this.compare_race.as_deref() != Some(race_id.as_str());
                                this.compare_race = if opening { Some(race_id.clone()) } else { None };
                                if opening {
                                    let sessions: Vec<Id> = this
                                        .races
                                        .iter()
                                        .find(|race| race.id == race_id)
                                        .map(|race| race.lanes.iter().filter_map(|lane| lane.session.clone()).collect())
                                        .unwrap_or_default();
                                    for session in sessions {
                                        this.diff_requested.remove(&session);
                                        this.diff_marks.remove(&session);
                                        this.fetch_diff(session, cx);
                                    }
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    ),
            )
            .child(lanes_row);
        if view.winner.is_some() {
            let winner_gone = view.lanes.iter().any(|lane| lane.is_winner && lane.folder_gone);
            board = board.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(div().text_sm().text_color(p.lime).child("Winner picked"))
                    .child(
                        Button::new(format!("fleet-merge-{merge_race}"))
                            .primary()
                            .small()
                            .label("Merge into main folder")
                            .tooltip(if winner_gone {
                                "Its folder is gone"
                            } else if view.main_dir.trim().is_empty() {
                                "Main folder not found for this project"
                            } else {
                                "Preview the winner changes, then merge into the main folder"
                            })
                            .disabled(playhead || winner_gone || view.main_dir.trim().is_empty())
                            .on_click(cx.listener(move |this, _, _, cx| this.prepare_merge(merge_race.clone(), cx)))
                            .into_any_element(),
                    )
                    .child(
                        Button::new(format!("fleet-remove-race-{remove_race}"))
                            .danger()
                            .small()
                            .label("Remove the other worktrees")
                            .disabled(playhead)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_remove_worktrees(remove_race.clone(), window, cx)
                            }))
                            .into_any_element(),
                    )
                    .when(view.main_dir.trim().is_empty(), |row| {
                        row.child(div().text_sm().text_color(p.amber).child("Main folder not found. Merge is off."))
                    })
                    .when(winner_gone, |row| {
                        row.child(div().text_sm().text_color(p.amber).child("Its folder is gone. Merge is off."))
                    }),
            );
        }
        board.into_any_element()
    }

    pub(super) fn compare_section(&self, p: Palette, view: &RaceView, _cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let lanes: Vec<compare::CompareLane> = view
            .lanes
            .iter()
            .map(|lane| compare::CompareLane {
                label: format!("Lane {}", lane.lane),
                files: lane.session.as_ref().and_then(|id| self.diffs.get(id)).cloned().unwrap_or_default(),
            })
            .collect();
        v_flex()
            .gap_2()
            .child(div().font_medium().child("Compare"))
            .child(compare::compare_view(p, &lanes))
            .into_any_element()
    }

    pub(super) fn merge_preview_view(
        &mut self,
        p: Palette,
        preview: &MergePreview,
        playhead: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let mut view = v_flex()
            .gap_2()
            .p_3()
            .rounded(p.corners.large)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .child(div().font_medium().child(format!("Merge preview for parallel run {}", preview.race_id)))
            .child(div().text_xs().text_color(p.muted).child(format!("Winner session {}", preview.winner)));
        if preview.main_dir.trim().is_empty() {
            view = view.child(
                div().text_sm().text_color(p.amber).child("Main folder not found for this project. The merge is off."),
            );
        } else {
            view =
                view.child(div().text_sm().text_color(p.muted).truncate().child(format!("Into {}", preview.main_dir)));
        }
        if !preview.choice.apply.is_empty() {
            view = view.child(div().text_sm().font_medium().child("Will change"));
        }
        if preview.choice.apply.is_empty() {
            view = view.child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Nothing would change: no file has a patch that can be applied."),
            );
        }
        for file in &preview.choice.apply {
            view = view.child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(file.file.clone()))
                    .child(div().text_xs().text_color(p.leaf).child(format!("+{}", file.additions)))
                    .child(div().text_xs().text_color(p.coral).child(format!("-{}", file.deletions))),
            );
        }
        if !preview.choice.skipped.is_empty() {
            view = view.child(div().text_sm().font_medium().child("Skipped"));
        }
        for (file, reason) in &preview.choice.skipped {
            view = view.child(div().text_xs().text_color(p.amber).child(format!("Skipped {file}: {reason}")));
        }
        view = view.child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("fleet-merge-apply")
                        .primary()
                        .small()
                        .label("Apply these changes")
                        .tooltip(if preview.main_dir.trim().is_empty() && self.demo_race.is_none() {
                            "Main folder not found for this project"
                        } else {
                            "These files will change in the main folder"
                        })
                        .disabled(
                            playhead
                                || preview.choice.apply.is_empty()
                                || (preview.main_dir.trim().is_empty() && self.demo_race.is_none()),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.confirm_merge(window, cx)))
                        .into_any_element(),
                )
                .child(
                    Button::new("fleet-merge-cancel")
                        .ghost()
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.merge_preview = None;
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
        );
        view.into_any_element()
    }

    pub(super) fn demo_board(&mut self, p: Palette, playhead: bool, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let Some(demo) = &self.demo_race else {
            return div().into_any_element();
        };
        let lanes: Vec<DemoLaneView> = demo
            .lanes
            .iter()
            .map(|lane| DemoLaneView {
                label: lane.label.clone(),
                model: lane.model.clone(),
                agent: lane.agent.clone(),
                words: lane.words.clone(),
                lines: lane.lines.iter().rev().take(3).rev().cloned().collect(),
                diff: race::diff_totals(&lane.diffs),
                cost: lane.cost,
                checks: lane.checks.clone(),
                elapsed_s: lane.elapsed_s,
                done: lane.done,
            })
            .collect();
        let winner = demo.winner;
        let task = demo.task.clone();
        let mut row = h_flex().gap_3().flex_wrap().items_start();
        for (ix, lane) in lanes.into_iter().enumerate() {
            let DemoLaneView { label, model, agent, words, lines, diff, cost, checks, elapsed_s, done } = lane;
            let mut card_view = v_flex()
                .gap_2()
                .w(px(300.))
                .flex_none()
                .p_3()
                .rounded(p.corners.large)
                .border_1()
                .border_color(if winner == Some(ix) { p.lime } else { p.line })
                .bg(p.raised)
                .child(
                    h_flex().gap_2().child(div().font_medium().child(label.clone())).when(winner == Some(ix), |head| {
                        head.child(div().text_xs().text_color(p.lime).child("Winner"))
                    }),
                )
                .child(div().text_sm().child(words.clone()))
                .child(div().text_xs().text_color(p.muted).child(format!("{model} \u{b7} {agent}")));
            for line in &lines {
                card_view = card_view.child(div().text_sm().text_color(p.muted).truncate().child(line.clone()));
            }
            let files_line = if done {
                format!("+{} -{} \u{b7} {}s \u{b7} {}", diff.0, diff.1, elapsed_s, card::money(cost))
            } else {
                format!("{}s \u{b7} {}", elapsed_s, card::money(cost))
            };
            card_view = card_view.child(div().text_xs().text_color(p.muted).child(files_line)).child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child(checks.clone().unwrap_or_else(|| "Checks not run".to_owned())),
            );
            card_view = card_view.child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new(format!("fleet-demo-checks-{ix}"))
                            .ghost()
                            .small()
                            .label("Run checks")
                            .disabled(playhead)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(demo) = &mut this.demo_race {
                                    demo.run_checks(ix);
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    )
                    .child(
                        Button::new(format!("fleet-demo-pick-{ix}"))
                            .small()
                            .label(if winner == Some(ix) { "Winner" } else { "Pick winner" })
                            .selected(winner == Some(ix))
                            .disabled(playhead)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(demo) = &mut this.demo_race {
                                    demo.winner = Some(ix);
                                }
                                this.winners.insert("demo".to_owned(), Id::from(format!("demo-lane-{ix}")));
                                cx.notify();
                            }))
                            .into_any_element(),
                    ),
            );
            row = row.child(card_view);
        }
        let mut board = v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(div().font_medium().child("Parallel run (demo)"))
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(task)),
            )
            .child(row);
        if winner.is_some() {
            board = board.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(div().text_sm().text_color(p.lime).child("Winner picked"))
                    .child(
                        Button::new("fleet-demo-merge")
                            .primary()
                            .small()
                            .label("Merge into main folder")
                            .disabled(playhead)
                            .on_click(cx.listener(|this, _, _, cx| this.prepare_merge("demo".to_owned(), cx)))
                            .into_any_element(),
                    )
                    .child(
                        Button::new("fleet-demo-remove")
                            .danger()
                            .small()
                            .label("Remove the other worktrees")
                            .disabled(playhead)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_remove_worktrees("demo".to_owned(), window, cx)
                            }))
                            .into_any_element(),
                    ),
            );
        }
        board.into_any_element()
    }
}
