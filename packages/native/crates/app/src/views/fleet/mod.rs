//! Agents: every agent in the open session, and races between lanes.

pub(crate) mod card;
mod compare;
pub mod portrait;
mod race;
mod race_board;
mod race_demo;
mod race_merge;
mod race_view;
pub(crate) mod rows;
mod start;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use banyan_client::model::*;
use banyan_client::{ApiError, Id, Store, engine};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Sizable, StyledExt, WindowExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, FocusHandle, Subscription, Task, Window, div, px};

use crate::settings::Settings;
use crate::state::AppState;
use crate::state::{Signal, Stage};
use crate::theme::Palette;
use card::CardData;
pub use card::working_at;
use portrait::Portraits;
use race_view::{LanePlan, LocalRace, MergePreview};
use rows::{Row, tell_all_targets};

pub struct Fleet {
    state: Entity<AppState>,
    open_rows: HashSet<Id>,
    earlier_open: bool,
    portraits: Entity<Portraits>,
    /// Too little room for the columns on the right of a row.
    narrow: bool,
    /// How many subagents may work at once. Unknown until the engine answers.
    slots: Option<u32>,
    steer_inputs: HashMap<Id, Entity<InputState>>,
    steer_subs: Vec<Subscription>,
    tell_all_open: bool,
    tell_all_input: Entity<InputState>,
    tell_all_focus: FocusHandle,
    _tell_sub: Subscription,
    race_task: Entity<InputState>,
    race_panel_open: bool,
    lane_plans: Vec<LanePlan>,
    /// Likely cost words per lane, worked out when the lanes change so the
    /// panel itself never does the arithmetic while drawing.
    /// The agent whose model is being chosen, and the search for it.
    lane_picking: Option<usize>,
    lane_search: Entity<InputState>,
    lane_estimate_lines: Vec<(String, String)>,
    lane_estimate_total: Option<String>,
    lane_estimate_models: Vec<Option<ModelRef>>,
    lane_estimate_stamp: u64,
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
    slots_for: Option<Id>,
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
        let race_task = cx.new(|cx| InputState::new(window, cx).placeholder("The task every agent gets"));
        let tell_all_input = cx.new(|cx| InputState::new(window, cx).placeholder("Tell all working agents"));
        let tell_sub = cx.subscribe_in(&tell_all_input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.send_tell_all(window, cx);
            }
        });
        let lane_search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a model"));
        cx.observe(&lane_search, |_, _, cx| cx.notify()).detach();
        let portraits = cx.new(|_| Portraits::default());
        cx.observe(&portraits, |_, _, cx| cx.notify()).detach();
        let subscriptions = vec![cx.subscribe_in(&state, window, |this, _, signal, window, cx| {
            if this.race_panel_open {
                this.refresh_lane_estimates(cx);
            }
            match signal {
                Signal::Active | Signal::Store(banyan_client::Change::Sessions) => {
                    this.refresh_remote(window, cx);
                    cx.notify();
                }
                Signal::Done(_) | Signal::Notice(_) => {}
                _ => cx.notify(),
            }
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
            open_rows: HashSet::new(),
            earlier_open: false,
            portraits,
            narrow: false,
            slots: None,
            steer_inputs: HashMap::new(),
            steer_subs: Vec::new(),
            tell_all_open: false,
            tell_all_input,
            tell_all_focus: cx.focus_handle(),
            _tell_sub: tell_sub,
            race_task,
            race_panel_open: false,
            lane_plans: Vec::new(),
            lane_picking: None,
            lane_search,
            lane_estimate_lines: Vec::new(),
            lane_estimate_total: None,
            lane_estimate_models: Vec::new(),
            lane_estimate_stamp: 0,
            races: Vec::new(),
            winners: HashMap::new(),
            diffs: HashMap::new(),
            diff_requested: HashSet::new(),
            diff_marks: HashMap::new(),
            gone: HashSet::new(),
            slots_for: None,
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
        if self.slots_for.as_ref() == Some(&active) {
            return;
        }
        let state = self.state.read(cx);
        let Some(api) = state.api.clone() else { return };
        let request = api.mesh_limits(&state.directory);
        self.slots_for = Some(active);
        // An engine without this answer only means the page shows no slots.
        cx.spawn(async move |this, cx| {
            let Ok(answer) = request.await else { return };
            this.update(cx, |fleet, cx| {
                fleet.slots = Some(engine::parse_limits(&answer).max_subagents);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_slots(&mut self, slots: u32, cx: &mut Context<Self>) {
        let slots = slots.clamp(1, 20);
        let before = self.slots.replace(slots);
        cx.notify();
        if self.is_demo(cx) {
            return;
        }
        let state = self.state.read(cx);
        let Some(api) = state.api.clone() else {
            self.slots = before;
            return;
        };
        let request = api.mesh_limits_set(&state.directory, slots);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |fleet, cx| {
                let failed = match answer {
                    Ok(value) => {
                        let parsed = engine::parse_limits_set(&value);
                        (!parsed.ok).then(|| parsed.error.unwrap_or_else(|| "the service refused".to_owned()))
                    }
                    Err(error) => Some(error.to_string()),
                };
                if let Some(reason) = failed {
                    // A newer press may have moved it on. Only this one is taken back.
                    if fleet.slots == Some(slots) {
                        fleet.slots = before;
                    }
                    fleet.notice(format!("Could not change the number of slots: {reason}"), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Tell it something while it works"));
        let target = id.clone();
        let sub = cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.send_input(&target, window, cx);
            }
        });
        self.steer_subs.push(sub);
        self.steer_inputs.insert(id.clone(), input.clone());
        input
    }

    /// Sends what is typed in an agent's field and clears it.
    fn send_input(&mut self, id: &Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.steer_inputs.get(id).cloned() else { return };
        let text = input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        input.update(cx, |input, cx| input.set_value("", window, cx));
        self.send_steer(id, text, cx);
    }

    fn open_tell_all(&mut self, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tell_all_open {
            self.tell_all_open = true;
            self.tell_all_input.update(cx, |input, cx| {
                input.set_placeholder(format!("Tell all {count} working agents"), window, cx);
                input.set_value("", window, cx);
            });
        }
        self.tell_all_input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn close_tell_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_all_open = false;
        self.tell_all_focus.focus(window, cx);
        cx.notify();
    }

    /// Sends the typed words to every subagent working now, then closes.
    fn send_tell_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.tell_all_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let targets = {
            let state = self.state.read(cx);
            if state.playhead.is_some() {
                Vec::new()
            } else {
                let earlier = state.earlier();
                let rows: Vec<Row> =
                    state.family().iter().filter_map(|id| Row::of(state, id, earlier.contains(id))).collect();
                tell_all_targets(&rows)
            }
        };
        if targets.is_empty() {
            self.close_tell_all(window, cx);
            return;
        }
        let told = targets.len();
        for id in &targets {
            self.send_steer(id, text.clone(), cx);
        }
        self.tell_all_input.update(cx, |input, cx| input.set_value("", window, cx));
        let words = if told == 1 { "Told 1 agent.".to_owned() } else { format!("Told {told} agents.") };
        self.notice(words, cx);
        self.close_tell_all(window, cx);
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

impl Render for Fleet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_races(cx);
        let p = Palette::of(cx);
        // The rows' own width: the window without the side columns the settings show.
        let settings = Settings::get(cx);
        let beside = if settings.show_chat { settings.chat_width } else { 0.0 }
            + if settings.show_sessions { 250.0 } else { 0.0 };
        self.narrow = window.viewport_size().width < px(620.0 + beside);
        if self.slots.is_none() && self.is_demo(cx) {
            self.slots = Some(5);
        }
        let (rows, playhead, openable) = {
            let state = self.state.read(cx);
            let live = state.playhead.is_none();
            let earlier = state.earlier();
            let rows: Vec<Row> =
                state.family().iter().filter_map(|id| Row::of(state, id, earlier.contains(id))).collect();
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
            (rows, state.playhead.is_some(), openable)
        };
        let ids: Vec<Id> = rows.iter().map(|row| row.card.id.clone()).collect();
        self.portraits.update(cx, |portraits, cx| portraits.keep(&ids, cx));
        let subagents = rows.iter().filter(|row| !row.card.is_lead).count();
        let cards: Vec<CardData> = rows.iter().map(|row| row.card.clone()).collect();
        let races_view = self.race_views(&cards, cx);
        let mut body = v_flex().px_5().py_4();
        if !rows.is_empty() {
            body = body.child(self.heading(p, &rows, playhead, cx));
        }
        // Above the agents: a run waits for the user's choice, and the list below can be long.
        let mut runs = v_flex().gap_4();
        if self.race_panel_open {
            runs = runs.child(self.race_panel(p, playhead, cx));
        }
        if self.demo_race.is_some() {
            runs = runs.child(self.demo_board(p, playhead, cx));
        }
        for race_view in &races_view {
            runs = runs.child(self.race_board(p, race_view, playhead, cx));
            if self.compare_race.as_deref() == Some(race_view.id.as_str()) {
                runs = runs.child(self.compare_section(p, race_view, cx));
            }
        }
        if let Some(preview) = self.merge_preview.clone() {
            runs = runs.child(self.merge_preview_view(p, &preview, playhead, cx));
        }
        if self.race_panel_open || self.demo_race.is_some() || self.merge_preview.is_some() || !races_view.is_empty() {
            body = body.child(runs.pt_4());
        }
        if !rows.is_empty() {
            body = body.children(self.groups(p, &rows, window, cx));
        }
        let mut extra = v_flex().pt_5().gap_4();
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
                        .child("No session is open. Open one to see its agents, or start a parallel run from it."),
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
            extra = extra.child(list);
        }
        if subagents == 0 && !rows.is_empty() {
            extra = extra.child(div().text_sm().text_color(p.muted).child(
                "Subagents appear here when the lead starts one. A parallel run gives one task to several agents.",
            ));
        }
        body = body.child(extra);
        v_flex()
            .size_full()
            .min_w_0()
            .text_color(p.text)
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

fn short_model(label: &str) -> String {
    label.rsplit('/').next().unwrap_or(label).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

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
