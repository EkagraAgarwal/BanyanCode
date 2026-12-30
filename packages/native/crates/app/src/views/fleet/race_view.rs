//! Race state for the Agents view: starting races and running checks.
//! The board rendering is in `race_board`, merging in `race_merge`.

use banyan_client::Id;
use banyan_client::api::{CreateSession, Prompt};
use banyan_client::model::*;
use gpui_kit::{App, Context, Window};
use serde_json::json;

use super::card::CardData;
use super::race;
use super::race_demo;
use super::{Fleet, card};

pub(super) struct LanePlan {
    pub(super) model: Option<ModelRef>,
    pub(super) agent: Option<String>,
}

pub(super) struct LocalLane {
    pub(super) lane: u32,
    pub(super) session: Option<Id>,
    pub(super) dir: String,
    pub(super) error: Option<String>,
}

pub(super) struct LocalRace {
    pub(super) id: String,
    pub(super) task: String,
    pub(super) project: String,
    pub(super) main_dir: String,
    pub(super) lanes: Vec<LocalLane>,
}

pub(super) struct RaceLaneView {
    pub(super) lane: u32,
    pub(super) session: Option<Id>,
    pub(super) dir: String,
    pub(super) model_label: String,
    pub(super) agent_label: String,
    pub(super) words: String,
    pub(super) tail: Vec<String>,
    pub(super) elapsed_ms: Millis,
    pub(super) diff: (u32, u32),
    pub(super) has_diff: bool,
    pub(super) folder_gone: bool,
    pub(super) cost: f64,
    pub(super) checks: Option<String>,
    pub(super) checks_running: bool,
    pub(super) error: Option<String>,
    pub(super) is_winner: bool,
}

pub(super) struct RaceView {
    pub(super) id: String,
    pub(super) task: String,
    pub(super) main_dir: String,
    pub(super) lanes: Vec<RaceLaneView>,
    pub(super) winner: Option<Id>,
}

pub(super) struct DemoLaneView {
    pub(super) label: String,
    pub(super) model: String,
    pub(super) agent: String,
    pub(super) words: String,
    pub(super) lines: Vec<String>,
    pub(super) diff: (u32, u32),
    pub(super) cost: f64,
    pub(super) checks: Option<String>,
    pub(super) elapsed_s: u64,
    pub(super) done: bool,
}

#[derive(Clone)]
pub(super) struct MergePreview {
    pub(super) race_id: String,
    pub(super) winner: Id,
    pub(super) main_dir: String,
    pub(super) choice: race::MergeChoice,
}

impl Fleet {
    pub(super) fn main_dir_for(&self, project: &str, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        race::main_dir_for_project(&state.store.projects, project)
    }

    pub(super) fn active_project(&self, cx: &App) -> String {
        let state = self.state.read(cx);
        state
            .active
            .as_ref()
            .and_then(|id| state.store.session(id))
            .map_or_else(String::new, |known| known.info.project.clone())
    }

    pub(super) fn race_views(&self, cards: &[CardData], cx: &App) -> Vec<RaceView> {
        let state = self.state.read(cx);
        let moment = state.moment();
        self.races
            .iter()
            .map(|local| {
                let main_dir = race::main_dir_for_project(&state.store.projects, &local.project)
                    .unwrap_or_else(|| local.main_dir.clone());
                let lanes = local
                    .lanes
                    .iter()
                    .map(|lane| {
                        // Lane sessions are top-level, so they are not in the
                        // open session's family cards. Build their card data
                        // straight from the store when no family card matches,
                        // or every lane would read as Starting forever.
                        let live = state.playhead.is_none();
                        let built = lane.session.as_ref().and_then(|id| state.store.session(id)).map(|known| {
                            let id = &known.info.id;
                            let transcript = state.store.transcript(id);
                            let needs = live
                                && (state.store.permissions.iter().any(|request| &request.session == id)
                                    || state.store.forms.iter().any(|form| &form.session == id));
                            let context = if live {
                                state.store.context_used(id)
                            } else {
                                card::context_at(&state.store, transcript, moment)
                            };
                            card::build(known, transcript, needs, moment, live, context)
                        });
                        let base = lane
                            .session
                            .as_ref()
                            .and_then(|id| cards.iter().find(|data| &data.id == id))
                            .cloned()
                            .or(built);
                        let (words, model_label, agent_label, elapsed, tail, cost) = match (&lane.session, &base) {
                            (Some(_), Some(data)) => (
                                data.words.clone(),
                                data.model_label.clone(),
                                data.agent.clone().unwrap_or_default(),
                                data.elapsed_ms,
                                lane.session
                                    .as_ref()
                                    .and_then(|id| state.store.transcript(id))
                                    .map(|known| card::tail_lines(Some(known), moment, 3))
                                    .unwrap_or_default(),
                                data.cost,
                            ),
                            _ => (
                                lane.error.clone().unwrap_or_else(|| "Starting".to_owned()),
                                String::new(),
                                String::new(),
                                0.0,
                                Vec::new(),
                                0.0,
                            ),
                        };
                        let diff = lane
                            .session
                            .as_ref()
                            .and_then(|id| self.diffs.get(id))
                            .map_or((0, 0), |diffs| race::diff_totals(diffs));
                        let has_diff = lane.session.as_ref().is_some_and(|id| self.diffs.contains_key(id));
                        RaceLaneView {
                            lane: lane.lane,
                            session: lane.session.clone(),
                            dir: lane.dir.clone(),
                            model_label,
                            agent_label,
                            words,
                            tail,
                            elapsed_ms: elapsed,
                            diff,
                            has_diff,
                            folder_gone: lane.session.as_ref().is_some_and(|id| self.gone.contains(id)),
                            cost,
                            checks: lane.session.as_ref().and_then(|id| self.checks.get(id)).cloned(),
                            checks_running: lane.session.as_ref().is_some_and(|id| self.checks_running.contains(id)),
                            error: lane.error.clone(),
                            is_winner: lane.session.is_some() && self.winners.get(&local.id) == lane.session.as_ref(),
                        }
                    })
                    .collect();
                RaceView {
                    id: local.id.clone(),
                    task: local.task.clone(),
                    main_dir,
                    lanes,
                    winner: self.winners.get(&local.id).cloned(),
                }
            })
            .collect()
    }

    pub(super) fn ensure_lane_plans(&mut self, cx: &mut Context<Self>) {
        if !self.lane_plans.is_empty() {
            return;
        }
        let (model, agent) = {
            let state = self.state.read(cx);
            let info = state.active.as_ref().and_then(|id| state.store.session(id)).map(|known| &known.info);
            (info.and_then(|info| info.model.clone()), info.and_then(|info| info.agent.clone()))
        };
        self.lane_plans = (0..3).map(|_| LanePlan { model: model.clone(), agent: agent.clone() }).collect();
    }

    pub(super) fn cycle_model(&mut self, lane: usize, cx: &mut Context<Self>) {
        let models = model_refs(&self.state.read(cx).store);
        if models.is_empty() {
            return;
        }
        {
            let Some(plan) = self.lane_plans.get_mut(lane) else { return };
            let at = plan.model.as_ref().and_then(|model| models.iter().position(|candidate| candidate == model));
            plan.model = Some(models[at.map_or(0, |ix| (ix + 1) % models.len())].clone());
        }
        self.refresh_lane_estimates(cx);
    }

    pub(super) fn cycle_agent(&mut self, lane: usize, cx: &mut Context<Self>) {
        let agents: Vec<Option<String>> = {
            let state = self.state.read(cx);
            let visible: Vec<&AgentInfo> = state.store.agents.iter().filter(|agent| !agent.hidden).collect();
            let source: Vec<&AgentInfo> =
                if visible.is_empty() { state.store.agents.iter().collect() } else { visible };
            let mut options = vec![None];
            options.extend(source.iter().map(|agent| Some(agent.id.clone())));
            options
        };
        {
            let Some(plan) = self.lane_plans.get_mut(lane) else { return };
            let at = agents.iter().position(|agent| agent == &plan.agent).unwrap_or(0);
            plan.agent = agents[(at + 1) % agents.len()].clone();
        }
        self.refresh_lane_estimates(cx);
    }

    pub(super) fn start_race(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.starting || self.state.read(cx).playhead.is_some() {
            return;
        }
        self.ensure_lane_plans(cx);
        let task = self.race_task.read(cx).value().trim().to_owned();
        if task.is_empty() {
            self.notice("Describe the task for the run first.", cx);
            return;
        }
        if self.is_demo(cx) {
            let count = self.lane_plans.len();
            self.demo_race = Some(race_demo::DemoRace::start(task, count));
            self.race_panel_open = false;
            cx.notify();
            return;
        }
        let (api, project, main_dir, default_model) = {
            let state = self.state.read(cx);
            let Some(api) = state.api.clone() else {
                self.notice("The service is not connected, so a run cannot start.", cx);
                return;
            };
            let info = state.active.as_ref().and_then(|id| state.store.session(id)).map(|known| &known.info);
            let project = info.map_or_else(String::new, |info| info.project.clone());
            // The main folder comes from the project list, never the open
            // session's folder: that may be a race lane's own worktree.
            let main_dir = race::main_dir_for_project(&state.store.projects, &project);
            (api, project, main_dir, info.and_then(|info| info.model.clone()))
        };
        if project.is_empty() {
            self.notice("Open a session first, so the run knows which project to use.", cx);
            return;
        }
        let Some(main_dir) = main_dir else {
            self.notice("Main folder not found for this project, so the run cannot start.", cx);
            return;
        };
        let race_id = race::race_id(crate::state::now());
        let plans: Vec<(Option<ModelRef>, Option<String>)> = self
            .lane_plans
            .iter()
            .map(|plan| (plan.model.clone().or_else(|| default_model.clone()), plan.agent.clone()))
            .collect();
        self.races.push(LocalRace {
            id: race_id.clone(),
            task: task.clone(),
            project: project.clone(),
            main_dir: main_dir.clone(),
            lanes: plans
                .iter()
                .enumerate()
                .map(|(ix, _)| LocalLane { lane: ix as u32 + 1, session: None, dir: String::new(), error: None })
                .collect(),
        });
        self.race_panel_open = false;
        self.starting = true;
        cx.notify();
        let job = cx.spawn_in(window, async move |this, cx| {
            for (ix, (model, agent)) in plans.into_iter().enumerate() {
                let lane = ix as u32 + 1;
                let name = format!("{race_id}-{lane}");
                let dir = match api.create_worktree(&project, Some(name), None).await {
                    Ok(dir) => dir,
                    Err(error) => {
                        set_lane(&this, cx, &race_id, lane, None, None, Some(format!("{error}")));
                        continue;
                    }
                };
                let mut metadata = indexmap::IndexMap::new();
                metadata.insert("race".to_owned(), json!(race_id));
                metadata.insert("lane".to_owned(), json!(lane));
                let create = CreateSession {
                    title: Some(format!("Race lane {lane}: {}", card::one_line(&task, 40))),
                    agent,
                    model,
                    directory: Some(dir.clone()),
                    parent: None,
                    metadata,
                };
                let info = match api.create_session(create).await {
                    Ok(info) => info,
                    Err(error) => {
                        set_lane(&this, cx, &race_id, lane, None, Some(dir), Some(format!("{error}")));
                        continue;
                    }
                };
                if let Err(error) = api.prompt(&info.id, Prompt { text: task.clone(), ..Default::default() }).await {
                    set_lane(&this, cx, &race_id, lane, Some(info.id.clone()), Some(dir), Some(format!("{error}")));
                    continue;
                }
                set_lane(&this, cx, &race_id, lane, Some(info.id.clone()), Some(dir), None);
            }
            this.update_in(cx, |fleet, _, cx| {
                fleet.starting = false;
                cx.notify();
            })
            .ok();
        });
        job.detach();
    }

    pub(super) fn run_checks(&mut self, session: Id, dir: String, cx: &mut Context<Self>) {
        if !self.checks_running.insert(session.clone()) {
            return;
        }
        let fleet = cx.weak_entity();
        self.checks.insert(session.clone(), "Running checks".to_owned());
        cx.notify();
        self.state.update(cx, |state, cx| {
            let fleet2 = fleet.clone();
            let session2 = session.clone();
            let dir2 = dir.clone();
            state.call_then(
                "run the type check",
                cx,
                move |api| api.verify_typecheck(&dir2),
                move |state, typed, cx| {
                    let first = check_line("Typecheck", &typed);
                    let fleet3 = fleet2.clone();
                    let session3 = session2.clone();
                    state.call_then(
                        "run the tests",
                        cx,
                        move |api| api.verify_test(&dir, ""),
                        move |_, tested, cx| {
                            let line = format!("{first} \u{b7} {}", check_line("Tests", &tested));
                            fleet3
                                .update(cx, |fleet, cx| {
                                    fleet.checks.insert(session3.clone(), line);
                                    fleet.checks_running.remove(&session3);
                                    cx.notify();
                                })
                                .ok();
                        },
                    );
                },
            );
        });
    }

    pub(super) fn sync_races(&mut self, cx: &App) {
        let state = self.state.read(cx);
        let groups = race::group_races(state.store.sessions.values().map(|known| &known.info));
        for group in groups {
            if self.races.iter().any(|known| known.id == group.id) {
                for lane in &group.lanes {
                    if let Some(known) = state.store.session(&lane.session) {
                        let dir = known.info.location.directory.clone();
                        if let Some(race) = self.races.iter_mut().find(|race| race.id == group.id)
                            && let Some(slot) = race.lanes.iter_mut().find(|slot| slot.lane == lane.lane)
                        {
                            slot.session = Some(lane.session.clone());
                            if slot.dir.is_empty() {
                                slot.dir = dir;
                            }
                        }
                    }
                }
                continue;
            }
            let first = group.lanes.first().and_then(|lane| state.store.session(&lane.session));
            let project = first.map_or_else(String::new, |known| known.info.project.clone());
            let main_dir = race::main_dir_for_project(&state.store.projects, &project).unwrap_or_default();
            self.races.push(LocalRace {
                id: group.id.clone(),
                task: String::new(),
                project,
                main_dir,
                lanes: group
                    .lanes
                    .iter()
                    .map(|lane| {
                        let dir = state
                            .store
                            .session(&lane.session)
                            .map_or_else(String::new, |known| known.info.location.directory.clone());
                        LocalLane { lane: lane.lane, session: Some(lane.session.clone()), dir, error: None }
                    })
                    .collect(),
            });
        }
    }
}

fn model_refs(store: &banyan_client::Store) -> Vec<ModelRef> {
    store
        .models
        .iter()
        .map(|model| ModelRef {
            id: model.id.clone(),
            provider: model.provider.clone(),
            variant: model.variants.first().map(|variant| variant.id.clone()),
        })
        .collect()
}

fn check_line(kind: &str, result: &VerifyResult) -> String {
    match result.status.as_str() {
        "passed" => format!("{kind} passed"),
        "failed" => format!("{kind} failed"),
        "errored" => format!("{kind} errored"),
        other => format!("{kind} {other}"),
    }
}

fn set_lane<C>(
    this: &gpui_kit::WeakEntity<Fleet>,
    cx: &mut C,
    race_id: &str,
    lane: u32,
    session: Option<Id>,
    dir: Option<String>,
    error: Option<String>,
) where
    C: gpui_kit::AppContext,
{
    let race_id = race_id.to_owned();
    this.update_in(cx, move |fleet, _, cx| {
        if let Some(race) = fleet.races.iter_mut().find(|race| race.id == race_id)
            && let Some(slot) = race.lanes.iter_mut().find(|slot| slot.lane == lane)
        {
            if session.is_some() {
                slot.session = session;
            }
            if let Some(dir) = dir {
                slot.dir = dir;
            }
            slot.error = error;
        }
        cx.notify();
    })
    .ok();
}
