//! Agents: every agent in the open session, and races between lanes.

pub(crate) mod card;
mod compare;
mod race;
mod race_board;
mod race_demo;
mod race_merge;
mod race_view;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use banyan_client::model::*;
use banyan_client::{ApiError, Id, Store};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Subscription, Task, Window, div, px};
use serde_json::Value;

use crate::settings::Settings;
use crate::state::AppState;
use crate::state::{Signal, Stage};
use crate::theme::Palette;
use crate::views::settings::{self, Page};
use card::{Bucket, CardData, Filter};
use race_view::{LanePlan, LocalRace, MergePreview};

pub struct Fleet {
    state: Entity<AppState>,
    filter: Filter,
    steer_open: HashSet<Id>,
    steer_inputs: HashMap<Id, Entity<InputState>>,
    steer_subs: Vec<Subscription>,
    race_task: Entity<InputState>,
    race_panel_open: bool,
    lane_plans: Vec<LanePlan>,
    races: Vec<LocalRace>,
    winners: HashMap<String, Id>,
    diffs: HashMap<Id, Vec<FileDiff>>,
    diff_requested: HashSet<Id>,
    /// Transcript activity each stored diff (or failure) belongs to. A diff fetched
    /// before an agent edited anything must not stand in for the counts after it edits.
    diff_marks: HashMap<Id, u64>,
    /// Sessions whose folder the service can no longer find. Their cards say so
    /// instead of raising a toast on every load.
    gone: HashSet<Id>,
    stats_for: Option<Id>,
    stats_note: Option<String>,
    checks: HashMap<Id, String>,
    checks_running: HashSet<Id>,
    compare_race: Option<String>,
    merge_preview: Option<MergePreview>,
    starting: bool,
    demo_race: Option<race_demo::DemoRace>,
    _subs: Vec<Subscription>,
    _tick: Task<()>,
}

impl Fleet {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let race_task = cx.new(|cx| InputState::new(window, cx).placeholder("Describe the task for every lane"));
        let subscriptions = vec![cx.subscribe_in(&state, window, |this, _, signal, window, cx| match signal {
            Signal::Active | Signal::Store(banyan_client::Change::Sessions) => {
                this.refresh_remote(window, cx);
                cx.notify();
            }
            Signal::Done(_) | Signal::Notice(_) => {}
            _ => cx.notify(),
        })];
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |fleet, cx| {
                    let mut demo_moved = false;
                    if let Some(demo) = &mut fleet.demo_race
                        && demo.running()
                    {
                        demo.tick();
                        demo_moved = true;
                    }
                    let state = fleet.state.read(cx);
                    let show = state.stage == Stage::Fleet;
                    let working = state.playhead.is_none()
                        && state
                            .family()
                            .iter()
                            .any(|id| state.store.session(id).is_some_and(|known| known.run.is_live()));
                    if (demo_moved && show) || (working && show) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            state,
            filter: Filter::All,
            steer_open: HashSet::new(),
            steer_inputs: HashMap::new(),
            steer_subs: Vec::new(),
            race_task,
            race_panel_open: false,
            lane_plans: Vec::new(),
            races: Vec::new(),
            winners: HashMap::new(),
            diffs: HashMap::new(),
            diff_requested: HashSet::new(),
            diff_marks: HashMap::new(),
            gone: HashSet::new(),
            stats_for: None,
            stats_note: None,
            checks: HashMap::new(),
            checks_running: HashSet::new(),
            compare_race: None,
            merge_preview: None,
            starting: false,
            demo_race: None,
            _subs: subscriptions,
            _tick: tick,
        }
    }

    fn is_demo(&self, cx: &App) -> bool {
        self.state.read(cx).demo.is_some()
    }

    /// Change sizes and session totals from the server, fetched when the
    /// open session changes. In the demo the store already holds everything.
    /// The main folder never comes from here: race code reads it from the
    /// project's canonical path only.
    fn refresh_remote(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let (active, targets) = {
            let state = self.state.read(cx);
            if state.demo.is_some() || state.api.is_none() {
                return;
            }
            // Race lanes are top-level sessions outside the family, but
            // their change counts belong on the race board all the same.
            let lane_sessions: Vec<Id> = race::group_races(state.store.sessions.values().map(|known| &known.info))
                .iter()
                .flat_map(|group| group.lanes.iter().map(|lane| lane.session.clone()))
                .collect();
            let ids: Vec<Id> = state.family().into_iter().chain(lane_sessions).collect();
            let targets: Vec<(Id, u64)> = ids
                .into_iter()
                .map(|id| {
                    let mark = diff_mark(&state.store, &id);
                    (id, mark)
                })
                .collect();
            (state.active.clone(), targets)
        };
        let Some(active) = active else { return };
        for (id, mark) in targets {
            if self.diff_marks.get(&id) == Some(&mark) {
                continue;
            }
            self.fetch_diff(id, cx);
        }
        if self.stats_for.as_ref() == Some(&active) {
            return;
        }
        self.stats_for = Some(active);
        let stats_fleet = cx.weak_entity();
        self.state.update(cx, |state, cx| {
            state.call_then(
                "read session totals",
                cx,
                |api| api.session_stats(),
                move |_, value, cx| {
                    if let Some(note) = stats_note(&value) {
                        stats_fleet
                            .update(cx, |fleet, cx| {
                                fleet.stats_note = Some(note);
                                cx.notify();
                            })
                            .ok();
                    }
                },
            );
        });
    }

    fn fetch_diff(&mut self, id: Id, cx: &mut Context<Self>) {
        if !self.diff_requested.insert(id.clone()) {
            return;
        }
        let (api, mark) = {
            let state = self.state.read(cx);
            match &state.api {
                Some(api) => (api.clone(), diff_mark(&state.store, &id)),
                None => {
                    self.diff_requested.remove(&id);
                    return;
                }
            }
        };
        let target = id.clone();
        cx.spawn(async move |this, cx| {
            let answer = api.session_diff(&target, None, None, None).await;
            this.update(cx, |fleet, cx| fleet.diff_arrived(id.clone(), mark, answer, cx)).ok();
        })
        .detach();
    }

    /// Stores one diff answer. A folder the service cannot find marks the
    /// session gone instead of toasting; every other failure is told to the
    /// user once for this activity mark, as before. Answers older than the
    /// newest stored mark do not overwrite it.
    fn diff_arrived(&mut self, id: Id, mark: u64, answer: Result<Vec<FileDiff>, ApiError>, cx: &mut Context<Self>) {
        self.diff_requested.remove(&id);
        if self.diff_marks.get(&id).is_some_and(|stored| *stored > mark) {
            return;
        }
        self.diff_marks.insert(id.clone(), mark);
        match answer {
            Ok(diffs) => {
                self.gone.remove(&id);
                self.diffs.insert(id, diffs);
            }
            Err(error) if folder_gone(&error) => {
                self.gone.insert(id.clone());
                self.diffs.remove(&id);
            }
            Err(error) => {
                self.notice(format!("Could not load the changes: {error}"), cx);
            }
        }
        cx.notify();
    }

    fn steer_input(&mut self, id: &Id, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = self.steer_inputs.get(id) {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Tell this agent what to change"));
        let target = id.clone();
        let sub = cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let text = input.read(cx).value().trim().to_owned();
                if text.is_empty() {
                    return;
                }
                // Clear through the window the event arrived on: the weak
                // entity form looks the window up by entity and misses.
                input.update(cx, |state, icx| state.set_value("", window, icx));
                this.send_steer(&target, text, cx);
            }
        });
        self.steer_subs.push(sub);
        self.steer_inputs.insert(id.clone(), input.clone());
        input
    }

    fn open_chat(&self, id: &Id, cx: &mut Context<Self>) {
        let target = id.clone();
        self.state.update(cx, |state, cx| state.focus_on(Some(target), cx));
        Settings::change(cx, |settings| settings.show_chat = true);
    }

    fn show_changes(&self, id: &Id, cx: &mut Context<Self>) {
        let target = id.clone();
        self.state.update(cx, |state, cx| {
            state.focus_on(Some(target), cx);
            state.show(Stage::Review, cx);
        });
    }

    fn notice(&self, text: impl Into<gpui_kit::SharedString>, cx: &mut App) {
        self.state.update(cx, |state, cx| state.notice(text, cx));
    }

    fn send_steer(&self, id: &Id, text: String, cx: &mut Context<Self>) {
        if self.state.read(cx).playhead.is_some() {
            return;
        }
        let target = id.clone();
        self.state.update(cx, |state, cx| state.steer(&target, text, cx));
    }

    fn stop_one(&self, id: &Id, cx: &mut Context<Self>) {
        if self.state.read(cx).playhead.is_some() {
            return;
        }
        let target = id.clone();
        self.state.update(cx, |state, cx| state.interrupt(&target, cx));
    }

    fn stop_all_now(&self, cx: &mut Context<Self>) {
        let family = self.state.read(cx).family();
        for id in family {
            self.stop_one(&id, cx);
        }
    }

    fn confirm_stop_all(&self, window: &mut Window, cx: &mut Context<Self>) {
        let fleet = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let fleet = fleet.clone();
            alert
                .title("Stop all agents?")
                .description(
                    "Every running agent in this session will stop. Nothing you have already asked for is deleted.",
                )
                .cancel_text("Cancel")
                .show_cancel(true)
                .ok_text("Stop all")
                // `update`, not `update_in`: during dialog dispatch the app
                // has no current window for this entity, so update_in fails.
                .on_ok(move |_, _, app| {
                    fleet.clone().update(app, |fleet, cx| fleet.stop_all_now(cx)).ok();
                    true
                })
        });
    }
}

fn stats_note(value: &Value) -> Option<String> {
    let cost = value.get("totalCost").or_else(|| value.get("cost")).and_then(Value::as_f64).filter(|cost| *cost > 0.0);
    let count = value
        .get("sessionCount")
        .or_else(|| value.get("totalSessions"))
        .or_else(|| value.get("sessions"))
        .and_then(Value::as_f64)
        .filter(|count| *count > 0.0);
    match (cost, count) {
        (Some(cost), Some(count)) => Some(format!("All sessions: {} \u{b7} {}", count as i64, card::money(cost))),
        (Some(cost), None) => Some(format!("All sessions: {}", card::money(cost))),
        (None, Some(count)) => Some(format!("All sessions: {}", count as i64)),
        (None, None) => None,
    }
}

impl Render for Fleet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_races(cx);
        let p = Palette::of(cx);
        let narrow = window.viewport_size().width < px(950.0);
        let (cards, total, subagents, playhead, openable) = {
            let state = self.state.read(cx);
            let moment = state.moment();
            let live = state.playhead.is_none();
            let family = state.family();
            let depth_of = |id: &Id| {
                let mut depth = 0usize;
                let mut seen = HashSet::new();
                let mut current = state.store.session(id).and_then(|known| known.info.parent.clone());
                while let Some(parent) = current {
                    if !seen.insert(parent.clone()) {
                        break;
                    }
                    depth += 1;
                    current = state.store.session(&parent).and_then(|known| known.info.parent.clone());
                }
                depth
            };
            let mut built: Vec<CardData> = Vec::new();
            for id in &family {
                let Some(session) = state.store.session(id) else { continue };
                let transcript = state.store.transcript(id);
                let needs = live
                    && (state.store.permissions.iter().any(|request| &request.session == id)
                        || state.store.forms.iter().any(|form| &form.session == id));
                let context = if live {
                    state.store.context_used(id)
                } else {
                    card::context_at(&state.store, transcript, moment)
                };
                let mut data = card::build(session, transcript, needs, moment, live, context);
                data.depth = depth_of(id);
                built.push(data);
            }
            let total = card::totals(&built);
            let subagents = built.iter().filter(|data| !data.is_lead).count();
            // No session picker exists in the shell yet, so when nothing is
            // open the Agents view offers the known top-level sessions.
            let openable: Vec<(Id, String)> = if state.active.is_none() && live {
                let mut known: Vec<(f64, Id, String)> = state
                    .store
                    .sessions
                    .values()
                    .filter(|known| known.info.parent.is_none())
                    .map(|known| {
                        (
                            known.info.time.created,
                            known.info.id.clone(),
                            known.info.title.clone().unwrap_or_else(|| "Untitled session".to_owned()),
                        )
                    })
                    .collect();
                known.sort_by(|a, b| b.0.total_cmp(&a.0));
                known.into_iter().take(12).map(|(_, id, title)| (id, title)).collect()
            } else {
                Vec::new()
            };
            (built, total, subagents, state.playhead.is_some(), openable)
        };
        let races_view = self.race_views(&cards, cx);
        let header = self.header(p, &total, subagents, playhead, cx);
        let cards_row = self.cards(p, &cards, narrow, window, cx);
        let mut body = v_flex().gap_4().p_4();
        if !openable.is_empty() {
            let mut list = v_flex()
                .gap_2()
                .p_4()
                .rounded(p.corners.large)
                .border_1()
                .border_color(p.line)
                .bg(p.raised)
                .child(div().font_medium().child("Open a session"))
                .child(
                    div()
                        .text_sm()
                        .text_color(p.muted)
                        .child("No session is open. Open one to see its agents, or start a race from it."),
                );
            for (id, title) in openable {
                let target = id.clone();
                list = list.child(
                    Button::new(format!("fleet-open-session-{id}"))
                        .ghost()
                        .small()
                        .label(card::one_line(&title, 72))
                        .tooltip(title)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |state, cx| state.open(target.clone(), cx));
                        }))
                        .into_any_element(),
                );
            }
            body = body.child(list);
        }
        body = body.child(cards_row);
        if subagents == 0 {
            body = body.child(
                v_flex()
                    .gap_2()
                    .p_4()
                    .rounded(p.corners.large)
                    .border_1()
                    .border_color(p.line)
                    .bg(p.raised)
                    .child(div().font_medium().child("No subagents yet"))
                    .child(div().text_sm().text_color(p.muted).child("Subagents appear here when the lead agent starts one. You can also race several agents on one task."))
                    .child(self.race_button(p, playhead, cx)),
            );
        }
        if self.race_panel_open {
            body = body.child(self.race_panel(p, playhead, cx));
        }
        if self.demo_race.is_some() {
            body = body.child(self.demo_board(p, playhead, cx));
        }
        for race_view in &races_view {
            body = body.child(self.race_board(p, race_view, playhead, cx));
            if self.compare_race.as_deref() == Some(race_view.id.as_str()) {
                body = body.child(self.compare_section(p, race_view, cx));
            }
        }
        if let Some(preview) = self.merge_preview.clone() {
            body = body.child(self.merge_preview_view(p, &preview, playhead, cx));
        }
        v_flex()
            .size_full()
            .min_w_0()
            .text_color(p.text)
            .child(header)
            .when(playhead, |view| {
                view.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_sm()
                        .text_color(p.amber)
                        .border_b_1()
                        .border_color(p.line)
                        .child("Looking at an earlier moment. Actions are off while the playhead is set."),
                )
            })
            .child(div().flex_1().min_h_0().overflow_y_scrollbar().child(body))
    }
}

impl Fleet {
    fn header(
        &mut self,
        p: Palette,
        total: &card::Totals,
        subagents: usize,
        playhead: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let mut line = format!(
            "{} working \u{b7} {} waiting for you \u{b7} {} done \u{b7} {} \u{b7} {} tokens",
            total.working,
            total.needs_you,
            total.done,
            card::money(total.cost),
            card::compact(total.tokens)
        );
        if subagents > 0 {
            line.push_str(&format!(" \u{b7} {subagents} subagents"));
        }
        if let Some(note) = &self.stats_note {
            line.push_str(&format!(" \u{b7} {note}"));
        }
        let chips = Filter::ALL.map(|(filter, label)| {
            Button::new(format!("fleet-filter-{}", label.to_lowercase().replace(' ', "-")))
                .ghost()
                .small()
                .label(label)
                .selected(self.filter == filter)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = filter;
                    cx.notify();
                }))
                .into_any_element()
        });
        // Title and actions on one line, filters on the next: at narrow
        // widths a single row squeezes the title to one letter per line.
        v_flex()
            .gap_2()
            .px_4()
            .pt_3()
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_lg().font_semibold().child("Agents"))
                            .child(div().text_sm().text_color(p.muted).truncate().child(line)),
                    )
                    .child(
                        Button::new("fleet-stop-all")
                            .danger()
                            .small()
                            .label("Stop all")
                            .disabled(playhead || total.working == 0)
                            .tooltip("Stop every running agent in this session")
                            .on_click(cx.listener(|this, _, window, cx| this.confirm_stop_all(window, cx)))
                            .into_any_element(),
                    )
                    .child(
                        Button::new("fleet-change-models")
                            .small()
                            .label("Change models")
                            .tooltip("Choose the model of every agent")
                            .on_click(cx.listener(|this, _, window, cx| {
                                settings::open_page(this.state.clone(), Page::Agents, window, cx)
                            }))
                            .into_any_element(),
                    )
                    .child(self.race_button(p, playhead, cx)),
            )
            .child(h_flex().flex_wrap().gap_2().children(chips))
            .into_any_element()
    }

    fn cards(
        &mut self,
        p: Palette,
        cards: &[CardData],
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let titles: HashMap<Id, String> = cards.iter().map(|data| (data.id.clone(), data.title.clone())).collect();
        let visible: Vec<&CardData> = cards.iter().filter(|data| self.filter.passes(data.bucket)).collect();
        if visible.is_empty() {
            return div().text_sm().text_color(p.muted).child("No agents match this filter.").into_any_element();
        }
        let items: Vec<gpui_kit::AnyElement> = visible
            .iter()
            .map(|data| {
                let parent_title = data.parent.as_ref().and_then(|parent| titles.get(parent)).cloned();
                self.card(p, data, parent_title, narrow, window, cx)
            })
            .collect();
        if narrow {
            v_flex().gap_3().children(items).into_any_element()
        } else {
            h_flex().flex_wrap().items_start().gap_3().children(items).into_any_element()
        }
    }

    fn card(
        &mut self,
        p: Palette,
        data: &CardData,
        parent_title: Option<String>,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let paused = self.state.read(cx).playhead.is_some();
        let tone = if data.words.starts_with("Failed") {
            p.coral
        } else {
            match data.bucket {
                Bucket::Working => p.lime,
                Bucket::NeedsYou => p.amber,
                Bucket::Done => p.moss,
            }
        };
        let folder_is_gone = self.gone.contains(&data.id);
        let mut meta = format!("{} \u{b7} {}", card::duration(data.elapsed_ms), card::money(data.cost));
        meta.push_str(&format!(" \u{b7} {} tokens", card::compact(data.tokens)));
        if let Some(context) = data.context {
            meta.push_str(&format!(" \u{b7} {:.0}% of context", context * 100.0));
        }
        let id = data.id.clone();
        let open_id = id.clone();
        let steer_id = id.clone();
        let stop_id = id.clone();
        let changes_id = id.clone();
        let steer_open = self.steer_open.contains(&id);
        let mut inner = v_flex().gap_2().child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().size(px(8.)).rounded_full().bg(tone))
                .child(div().flex_1().min_w_0().truncate().font_medium().child(data.title.clone())),
        );
        if data.depth > 0 {
            let under = match &parent_title {
                Some(title) => format!("Under {title}"),
                None => "Under its parent agent".to_owned(),
            };
            inner = inner.child(div().text_xs().text_color(p.faint).child(under));
        }
        if !data.task.is_empty() {
            inner = inner.child(div().text_sm().text_color(p.muted).truncate().child(data.task.clone()));
        }
        let mut byline = data.words.clone();
        if !data.model_label.is_empty() {
            byline.push_str(&format!(" \u{b7} {}", short_model(&data.model_label)));
        } else if let Some(agent) = &data.agent {
            byline.push_str(&format!(" \u{b7} {agent}"));
        }
        inner = inner.child(div().text_sm().text_color(tone).truncate().child(byline));
        inner = inner.child(div().text_xs().text_color(p.muted).child(meta));
        if folder_is_gone {
            inner = inner.child(div().text_xs().text_color(p.amber).child("Its folder is gone"));
        }
        if data.tools.is_empty() {
            inner = inner.child(div().text_xs().text_color(p.faint).child("No tool calls yet"));
        } else {
            let strip = data.tools.iter().map(|kind| {
                div().w(px(10.)).h(px(4.)).rounded(p.corners.small).flex_none().bg(p.tool(*kind)).into_any_element()
            });
            inner = inner.child(h_flex().gap(px(2.)).children(strip));
        }
        let label = changes_label(self.diffs.get(&data.id).map(|diffs| diffs.as_slice()));
        let stop_running = data.working || data.bucket == Bucket::Working;
        inner = inner.child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new(format!("fleet-open-{id}"))
                        .small()
                        .label("Open chat")
                        .disabled(paused)
                        .on_click(cx.listener(move |this, _, _, cx| this.open_chat(&open_id, cx)))
                        .into_any_element(),
                )
                .child(
                    Button::new(format!("fleet-steer-{id}"))
                        .ghost()
                        .small()
                        .label("Steer")
                        .selected(steer_open)
                        .disabled(paused)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.steer_open.contains(&steer_id) {
                                this.steer_open.remove(&steer_id);
                            } else {
                                this.steer_open.insert(steer_id.clone());
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                )
                .child(
                    Button::new(format!("fleet-stop-{id}"))
                        .danger()
                        .small()
                        .label("Stop")
                        .disabled(paused || !stop_running)
                        .on_click(cx.listener(move |this, _, _, cx| this.stop_one(&stop_id, cx)))
                        .into_any_element(),
                )
                .child(
                    Button::new(format!("fleet-changes-{id}"))
                        .ghost()
                        .small()
                        .label(label)
                        .disabled(paused)
                        .on_click(cx.listener(move |this, _, _, cx| this.show_changes(&changes_id, cx)))
                        .into_any_element(),
                ),
        );
        if steer_open && !paused {
            let input = self.steer_input(&id, window, cx);
            inner = inner.child(
                v_flex()
                    .gap_1()
                    .child(Input::new(&input))
                    .child(div().text_xs().text_color(p.faint).child("Enter sends the steer")),
            );
        }
        let mut outer = div()
            .rounded(p.corners.large)
            .border_1()
            .border_color(if data.bucket == Bucket::NeedsYou { p.amber } else { p.line })
            .bg(p.raised)
            .p_3()
            .child(inner);
        outer = if narrow { outer.w_full() } else { outer.w(px(340.)).flex_none() };
        outer.into_any_element()
    }
}

/// Enough of a transcript to tell whether anything that could change a diff
/// happened since the stored answer: message count plus assistant part count.
/// Reading tools count too; refetching after a read is wasteful, but missing an
/// edit behind a stale fetch is worse, and activity signals arrive in batches.
fn diff_mark(store: &Store, id: &Id) -> u64 {
    let Some(transcript) = store.transcript(id) else {
        return 0;
    };
    let parts: usize = transcript
        .messages
        .iter()
        .map(|message| match &message.body {
            MessageBody::Assistant(assistant) => assistant.content.len(),
            _ => 0,
        })
        .sum();
    ((transcript.messages.len() as u64) << 32) | parts as u64
}

/// True when the service answered that the session's folder is not there.
/// Only this failure stays off the toast: the card says the folder is gone.
fn folder_gone(error: &ApiError) -> bool {
    error.kind.contains("Location") || error.message.contains("Location not found")
}

/// The Changes button label: counts only when a non-empty answer is stored.
/// Unknown, failed and genuinely empty answers all read plain "Changes"
/// rather than claiming +0 -0.
fn changes_label(diffs: Option<&[FileDiff]>) -> String {
    match diffs {
        Some(diffs) if !diffs.is_empty() => {
            let (additions, deletions) = race::diff_totals(diffs);
            format!("Changes +{additions} -{deletions}")
        }
        _ => "Changes".to_owned(),
    }
}

fn short_model(label: &str) -> String {
    label.rsplit('/').next().unwrap_or(label).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(additions: u32, deletions: u32) -> FileDiff {
        FileDiff { additions, deletions, ..Default::default() }
    }

    #[test]
    fn changes_label_shows_counts_only_when_known() {
        assert_eq!(changes_label(None), "Changes");
        assert_eq!(changes_label(Some(&[])), "Changes");
        assert_eq!(changes_label(Some(&[diff(3, 1)])), "Changes +3 -1");
        assert_eq!(changes_label(Some(&[diff(2, 0), diff(1, 4)])), "Changes +3 -4");
    }

    #[test]
    fn folder_gone_matches_only_location_failures() {
        let gone = ApiError {
            status: Some(404),
            kind: "Http".to_owned(),
            message: "Location not found: D:\\gone\\lane".to_owned(),
            force_required: false,
        };
        assert!(folder_gone(&gone));
        let tagged = ApiError {
            status: None,
            kind: "LocationNotFound".to_owned(),
            message: "missing".to_owned(),
            force_required: false,
        };
        assert!(folder_gone(&tagged));
        let other = ApiError {
            status: Some(401),
            kind: "Http".to_owned(),
            message: "The BanyanCode service did not accept the password.".to_owned(),
            force_required: false,
        };
        assert!(!folder_gone(&other));
        let network = ApiError {
            status: None,
            kind: "Network".to_owned(),
            message: "Could not reach it.".to_owned(),
            force_required: false,
        };
        assert!(!folder_gone(&network));
    }

    fn tool_message(id: &str) -> Message {
        Message {
            id: Id::from(id),
            time: MessageTime::default(),
            body: MessageBody::Assistant(Assistant {
                content: vec![Part::Tool(Box::new(ToolPart {
                    id: format!("call_{id}"),
                    name: "edit".to_owned(),
                    state: ToolState::Completed {
                        input: serde_json::json!({"filePath": "a.txt"}),
                        content: Vec::new(),
                        metadata: serde_json::Value::Null,
                    },
                    time: PartTime::default(),
                }))],
                ..Default::default()
            }),
        }
    }

    #[test]
    fn diff_mark_moves_when_the_transcript_grows() {
        let session = Id::from("s1");
        assert_eq!(diff_mark(&Store::default(), &session), 0);
        let mut store = Store::default();
        store.set_messages(&session, vec![tool_message("m1")], None);
        let first = diff_mark(&store, &session);
        assert_eq!(first, diff_mark(&store, &session), "a quiet transcript keeps its mark");
        store.set_messages(&session, vec![tool_message("m1"), tool_message("m2")], None);
        assert_ne!(first, diff_mark(&store, &session), "a new tool call must stale the stored diff");
    }
}
