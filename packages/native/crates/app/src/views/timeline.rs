//! The time-machine bar along the bottom of the main area.
//!
//! The scene [`Timeline`] owns the squeezed scale, lanes, marks and
//! playback stepping. This view turns the open family's transcripts into
//! lanes and marks, paints the rail with quads in a canvas, and moves
//! the shared playhead in [`AppState`] while the user drags, zooms or
//! plays. Dragging only seeks; files change only through the explicit
//! "Restore files" confirmation.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use banyan_client::model::{Id, MessageBody, Part, ToolKind, ToolState};
use banyan_client::{Change, Store};
use banyan_scene::timeline::{LaneInput, MarkInput, MarkKind, Timeline};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Bounds, Context, Entity, FocusHandle, Hsla, Pixels, ScrollHandle, Subscription, Task, Window,
    anchored, canvas, deferred, div, fill, img, point, px,
};

use crate::pace::{self, Pace};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::views::moment::{self, Moment};

// The transport row, then lanes that scroll when there are more than fit, then
// a fixed row of times. User messages are notches above the first lane.
const BAR_H: f32 = 42.0;
const NOTCH_H: f32 = 8.0;
const LANE_H: f32 = 22.0;
const TICKS_H: f32 = 20.0;

/// How tall the timeline is with a lane for each agent.
pub fn natural_height(agents: usize) -> f32 {
    BAR_H + NOTCH_H + LANE_H * agents.min(MAX_LANES) as f32 + TICKS_H + 8.0
}
/// Agents beyond this share the last lane.
const MAX_LANES: usize = 24;
const LABELS_W: f32 = 132.0;
const SPEEDS: [f64; 3] = [1.0, 4.0, 16.0];
const SEEK_FRAME: Duration = Duration::from_millis(16);
const JUMP_FRAME: Duration = Duration::from_millis(150);
const LIVE_TICK: Duration = Duration::from_secs(1);
const MIN_SPAN: f32 = 0.001;

// ---------------------------------------------------------------------
// Pure rail model: transcripts in, lanes and marks out.

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CallMark {
    /// Unique key: session id plus the tool part id.
    pub key: String,
    pub session: String,
    pub agent: String,
    pub message: String,
    pub start: f64,
    pub end: Option<f64>,
    pub kind: ToolKind,
    pub name: String,
    pub label: String,
    pub error: bool,
    pub check: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UserMark {
    pub session: String,
    pub message: String,
    pub start: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
struct AgentInfo {
    session: String,
    title: String,
    parent: Option<String>,
    started: f64,
    ended: Option<f64>,
}

/// What one incremental update did to the rail model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Update {
    Unchanged,
    Extended,
    Rebuilt,
}

pub(crate) struct RailModel {
    root: String,
    timeline: Timeline,
    calls: Vec<CallMark>,
    users: Vec<UserMark>,
    /// Session id to output lane index in `timeline.lanes`.
    lane_of: HashMap<String, usize>,
    /// Display lane keys in build order, to spot lane-shape changes.
    display: Vec<String>,
    /// Message ids per session, to spot replaced transcripts.
    seen: HashMap<String, Vec<String>>,
}

fn shorten(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}â€¦")
}

/// One-line human label for a tool call, used by the hover card.
fn tool_label(name: &str, input: Option<&serde_json::Value>) -> String {
    let (verb, target) = crate::words::describe(name, input, false);
    if target.is_empty() {
        let what = match ToolKind::of(name) {
            ToolKind::Read | ToolKind::Edit => "a file",
            ToolKind::Search | ToolKind::Verify => "the code",
            ToolKind::Shell => "a command",
            ToolKind::Web => "a page",
            ToolKind::Agent => "a subagent",
            ToolKind::Other => "a tool",
        };
        return format!("{verb} {what}");
    }
    format!("{verb} {}", shorten(&target, 56))
}

fn is_check(name: &str, input: Option<&serde_json::Value>) -> bool {
    if ToolKind::of(name) == ToolKind::Verify {
        return true;
    }
    match input.and_then(|v| v.get("command")).and_then(|v| v.as_str()) {
        Some(command) => {
            let lower = command.to_ascii_lowercase();
            lower.contains("test") || lower.contains("typecheck") || lower.contains("lint")
        }
        None => false,
    }
}

/// Scene mark kind for one call. Errors and checks outrank the tool kind
/// so the rail keeps its reserved colours for them.
fn scene_kind(call: &CallMark) -> MarkKind {
    if call.error {
        return MarkKind::Error;
    }
    if call.check {
        return MarkKind::Verify;
    }
    match call.kind {
        ToolKind::Read => MarkKind::Read,
        ToolKind::Search => MarkKind::Search,
        ToolKind::Edit => {
            if call.name.eq_ignore_ascii_case("write") {
                MarkKind::Writing
            } else {
                MarkKind::Edit
            }
        }
        ToolKind::Shell => MarkKind::Shell,
        ToolKind::Verify => MarkKind::Verify,
        ToolKind::Web => MarkKind::Web,
        ToolKind::Agent => MarkKind::Agent,
        ToolKind::Other => {
            if call.name.eq_ignore_ascii_case("question") {
                MarkKind::Permission
            } else {
                MarkKind::Thinking
            }
        }
    }
}

/// Calls and user messages for the family, in transcript order per agent.
fn extract(store: &Store, family: &[Id]) -> (Vec<AgentInfo>, Vec<CallMark>, Vec<UserMark>) {
    let mut agents = Vec::new();
    let mut calls = Vec::new();
    let mut users = Vec::new();
    for session_id in family {
        let Some(session) = store.session(session_id) else { continue };
        let info = &session.info;
        let session_key = info.id.to_string();
        let title = info.agent.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| session_key.clone());
        let mut agent_calls: Vec<CallMark> = Vec::new();
        let mut started = info.time.created;
        let mut ended: Option<f64> = None;
        let mut running = false;
        if let Some(transcript) = store.transcript(session_id) {
            for message in &transcript.messages {
                if message.time.created > 0.0 && (started <= 0.0 || message.time.created < started) {
                    started = message.time.created;
                }
                match &message.body {
                    MessageBody::User { text, .. } => {
                        if message.time.created > 0.0 {
                            users.push(UserMark {
                                session: session_key.clone(),
                                message: message.id.to_string(),
                                start: message.time.created,
                                text: shorten(text, 90),
                            });
                        }
                    }
                    MessageBody::Assistant(assistant) => {
                        for part in &assistant.content {
                            let Part::Tool(tool) = part else { continue };
                            // The part's creation time is stable from
                            // streaming through running to done, unlike
                            // the run time, which appears a beat later.
                            let start = [Some(tool.time.created), tool.time.ran, Some(message.time.created)]
                                .into_iter()
                                .flatten()
                                .find(|t| *t > 0.0);
                            let Some(start) = start else { continue };
                            let finished = matches!(tool.state, ToolState::Completed { .. } | ToolState::Error { .. });
                            let error = matches!(tool.state, ToolState::Error { .. });
                            let end = if finished {
                                Some(tool.time.completed.filter(|t| *t > 0.0).unwrap_or(start))
                            } else {
                                None
                            };
                            running |= !finished;
                            if end.is_none_or(|e| ended.is_none_or(|cur| e > cur)) {
                                ended = end.or(ended);
                            }
                            let agent =
                                if assistant.agent.is_empty() { title.clone() } else { assistant.agent.clone() };
                            agent_calls.push(CallMark {
                                key: format!("{session_key}:{}", tool.id),
                                session: session_key.clone(),
                                agent,
                                message: message.id.to_string(),
                                start,
                                end,
                                kind: ToolKind::of(&tool.name),
                                name: tool.name.clone(),
                                label: tool_label(&tool.name, tool.state.input()),
                                error,
                                check: is_check(&tool.name, tool.state.input()),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        agent_calls.sort_by(|a, b| a.start.total_cmp(&b.start).then_with(|| a.key.cmp(&b.key)));
        calls.extend(agent_calls);
        if running {
            ended = None;
        } else if ended.is_none() {
            ended = Some(info.time.updated.max(started));
        }
        agents.push(AgentInfo {
            session: session_key,
            title,
            parent: info.parent.as_ref().map(|p| p.to_string()),
            started,
            ended,
        });
    }
    (agents, calls, users)
}

#[derive(Clone, Debug, PartialEq)]
struct DisplayLane {
    key: String,
    title: String,
    parent: Option<String>,
    started: f64,
    ended: Option<f64>,
}

fn display_lanes(agents: &[AgentInfo], root: &str) -> (Vec<DisplayLane>, Vec<String>) {
    // Lead first, then the rest by when they started. Past what fits,
    // the tail folds into one "+N more" lane.
    let mut ordered: Vec<&AgentInfo> = agents.iter().collect();
    ordered.sort_by(|a, b| {
        let rank = |agent: &AgentInfo| if agent.session == root { 0 } else { 1 };
        rank(a).cmp(&rank(b)).then_with(|| a.started.total_cmp(&b.started)).then_with(|| a.session.cmp(&b.session))
    });
    let folded: Vec<&AgentInfo> =
        if ordered.len() > MAX_LANES { ordered[MAX_LANES - 1..].to_vec() } else { Vec::new() };
    let own_len = if folded.is_empty() { ordered.len() } else { MAX_LANES - 1 };
    let mut lanes: Vec<DisplayLane> = ordered[..own_len]
        .iter()
        .map(|a| DisplayLane {
            key: a.session.clone(),
            title: a.title.clone(),
            parent: a.parent.clone(),
            started: a.started,
            ended: a.ended,
        })
        .collect();
    let mut merged_keys = Vec::new();
    if !folded.is_empty() {
        let started = folded.iter().map(|a| a.started).fold(f64::INFINITY, f64::min);
        let ended = if folded.iter().any(|a| a.ended.is_none()) {
            None
        } else {
            folded.iter().filter_map(|a| a.ended).reduce(f64::max)
        };
        merged_keys = folded.iter().map(|a| a.session.clone()).collect();
        lanes.push(DisplayLane {
            key: "merged".into(),
            title: format!("+{} more", folded.len()),
            parent: None,
            started: if started.is_finite() { started } else { 0.0 },
            ended,
        });
    }
    (lanes, merged_keys)
}

fn mark_input(call: &CallMark, lane: u32) -> MarkInput {
    MarkInput {
        lane,
        kind: scene_kind(call),
        start: call.start,
        end: call.end,
        label: call.label.clone(),
        key: call.key.clone(),
        lines_added: 0,
        lines_removed: 0,
        failed: call.error,
    }
}

impl RailModel {
    fn build(store: &Store, family: &[Id], root: &Id, at: f64) -> RailModel {
        let root_key = root.to_string();
        let (agents, calls, users) = extract(store, family);
        let (lanes, merged) = display_lanes(&agents, &root_key);
        let index_of = |session: &str| -> u32 {
            lanes
                .iter()
                .position(|l| l.key == session)
                .unwrap_or_else(|| lanes.iter().position(|l| l.key == "merged").unwrap_or(0)) as u32
        };
        let lane_inputs: Vec<LaneInput> = lanes
            .iter()
            .map(|lane| LaneInput {
                id: lane.key.clone(),
                title: lane.title.clone(),
                parent: lane.parent.as_ref().and_then(|p| {
                    if p == &lane.key { None } else { lanes.iter().position(|l| &l.key == p).map(|ix| ix as u32) }
                }),
                started: lane.started,
                ended: lane.ended,
            })
            .collect::<Vec<_>>()
            .into_iter()
            .collect();
        let mut inputs: Vec<MarkInput> = calls.iter().map(|c| mark_input(c, index_of(&c.session))).collect();
        for user in &users {
            inputs.push(MarkInput {
                lane: index_of(&user.session),
                kind: MarkKind::Prompt,
                start: user.start,
                end: None,
                label: user.text.clone(),
                key: format!("user:{}", user.message),
                lines_added: 0,
                lines_removed: 0,
                failed: false,
            });
        }
        let timeline = Timeline::build(lane_inputs, inputs, at);
        let mut lane_of: HashMap<String, usize> = HashMap::new();
        for (ix, lane) in timeline.lanes.iter().enumerate() {
            lane_of.insert(lane.id.clone(), ix);
            if lane.id == "merged" {
                for session in &merged {
                    lane_of.insert(session.clone(), ix);
                }
            }
        }
        RailModel {
            root: root_key.clone(),
            timeline,
            calls,
            users,
            lane_of,
            display: lanes.iter().map(|l| l.key.clone()).collect(),
            seen: message_ids(store, family),
        }
    }

    /// Folds fresh transcript activity in without rebuilding the scale.
    /// A rebuild happens only when the session changed, messages were
    /// replaced, a call changed shape, or the lane assignment moved.
    fn update(&mut self, store: &Store, family: &[Id], root: &Id, at: f64) -> Update {
        if self.root != root.to_string() {
            return Update::Rebuilt;
        }
        let (agents, calls, users) = extract(store, family);
        let (lanes, _) = display_lanes(&agents, &self.root.clone());
        if lanes.iter().map(|l| l.key.clone()).collect::<Vec<_>>() != self.display {
            return Update::Rebuilt;
        }
        let fresh_ids = message_ids(store, family);
        if !append_only(&self.seen, &fresh_ids) {
            return Update::Rebuilt;
        }
        // Diff calls by key: new finished or running calls extend, a
        // running call that finishes goes through `finish`.
        let old: HashMap<&str, &CallMark> = self.calls.iter().map(|call| (call.key.as_str(), call)).collect();
        let fresh: HashSet<&str> = calls.iter().map(|call| call.key.as_str()).collect();
        let mut changed = false;
        for call in &calls {
            match old.get(call.key.as_str()) {
                None => {
                    let lane = *self.lane_of.get(&call.session).unwrap_or(&0) as u32;
                    self.timeline.extend(mark_input(call, lane), at);
                    changed = true;
                }
                Some(prev) => {
                    if prev.start != call.start || prev.kind != call.kind {
                        return Update::Rebuilt;
                    }
                    // The label fills in once a streaming call gets its
                    // input, so it can change without a shape change.
                    // Hover reads it from here, not from the scene mark.
                    changed |= prev.label != call.label || prev.check != call.check;
                    if prev.end != call.end || prev.error != call.error {
                        if prev.end.is_some() && call.end.is_none() {
                            return Update::Rebuilt;
                        }
                        self.timeline.finish(&call.key, call.end.unwrap_or(at), call.error);
                        changed = true;
                    }
                }
            }
        }
        if old.keys().any(|key| !fresh.contains(key)) {
            return Update::Rebuilt;
        }
        let old_users: HashSet<&str> = self.users.iter().map(|user| user.message.as_str()).collect();
        for user in &users {
            if !old_users.contains(user.message.as_str()) {
                let lane = *self.lane_of.get(&user.session).unwrap_or(&0) as u32;
                self.timeline.extend(
                    MarkInput {
                        lane,
                        kind: MarkKind::Prompt,
                        start: user.start,
                        end: None,
                        label: user.text.clone(),
                        key: format!("user:{}", user.message),
                        lines_added: 0,
                        lines_removed: 0,
                        failed: false,
                    },
                    at,
                );
                changed = true;
            }
        }
        (self.calls, self.users, self.seen) = (calls, users, fresh_ids);
        self.calls.sort_by(|a, b| a.start.total_cmp(&b.start).then_with(|| a.key.cmp(&b.key)));
        self.users.sort_by(|a, b| a.start.total_cmp(&b.start));
        if changed { Update::Extended } else { Update::Unchanged }
    }

    fn has_running(&self) -> bool {
        self.calls.iter().any(|c| c.end.is_none())
    }

    fn call(&self, key: &str) -> Option<&CallMark> {
        self.calls.iter().find(|c| c.key == key)
    }
}

fn message_ids(store: &Store, family: &[Id]) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for id in family {
        if let Some(transcript) = store.transcript(id) {
            out.insert(id.to_string(), transcript.messages.iter().map(|m| m.id.to_string()).collect());
        }
    }
    out
}

/// True when every session only gained messages at the end.
fn append_only(old: &HashMap<String, Vec<String>>, fresh: &HashMap<String, Vec<String>>) -> bool {
    fresh.iter().all(|(session, ids)| match old.get(session) {
        Some(prev) => prev.len() <= ids.len() && ids[..prev.len()] == prev[..],
        None => true,
    })
}

/// The last user message of the root session at or before `moment`:
/// the message "Restore files" goes back to.
pub(crate) fn restore_target<'a>(users: &'a [UserMark], root: &str, moment: f64) -> Option<&'a UserMark> {
    users.iter().filter(|u| u.session == root && u.start <= moment).max_by(|a, b| a.start.total_cmp(&b.start))
}

/// Clock label for a moment, `HH:MM:SS` in the same epoch basis the
/// ticks use for their offsets.
fn clock(ms: f64) -> String {
    let secs = if ms.is_finite() && ms > 0.0 { (ms / 1_000.0).floor() as u64 } else { 0 };
    format!("{:02}:{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
}

/// Relative label from the session start, matching the tick labels.
fn elapsed(ms: f64) -> String {
    let secs = if ms.is_finite() && ms > 0.0 { (ms / 1_000.0).floor() as u64 } else { 0 };
    if secs < 3_600 {
        format!("{}:{:02}", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3_600, (secs % 3_600) / 60)
    }
}

fn duration_label(ms: f64) -> String {
    if !ms.is_finite() || ms < 1_000.0 {
        return "under a second".into();
    }
    let secs = (ms / 1_000.0).floor() as u64;
    if secs < 60 {
        return format!("{secs} s");
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins} min");
    }
    let hours = mins / 60;
    let rest = mins % 60;
    if rest == 0 { format!("{hours} h") } else { format!("{hours} h {rest} min") }
}

/// The part of the squeezed strip on screen, in its 0..1 coordinates.
#[derive(Clone, Copy, Debug)]
struct Viewport {
    x0: f32,
    span: f32,
}

impl Viewport {
    fn full() -> Viewport {
        Viewport { x0: 0.0, span: 1.0 }
    }

    fn x1(&self) -> f32 {
        (self.x0 + self.span).min(1.0)
    }

    fn clamped(mut self) -> Viewport {
        self.span = self.span.clamp(MIN_SPAN, 1.0);
        self.x0 = self.x0.clamp(0.0, (1.0 - self.span).max(0.0));
        self
    }

    fn anchored_live(&self) -> Viewport {
        Viewport { x0: 1.0 - self.span, span: self.span }
    }
}

#[derive(Clone, Debug)]
struct Hover {
    key: String,
    title: String,
    agent: String,
    start: f64,
    end: Option<f64>,
    error: bool,
    /// Bar rectangle inside the rail, in pixels.
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

enum Drag {
    Seek,
    Pan { start_px: f32, start_x0: f32, went_live: bool },
}

pub struct TimelineBar {
    state: Entity<AppState>,
    _subs: Vec<Subscription>,
    model: Option<RailModel>,
    focus_handle: FocusHandle,
    rail_bounds: Rc<Cell<Bounds<Pixels>>>,
    hover: Option<Hover>,
    /// The moment under the pointer, and where the pointer is on the rail.
    under: Option<(f64, f32)>,
    moment: Entity<Moment>,
    drag: Option<Drag>,
    down_pos: Option<gpui_kit::Point<Pixels>>,
    down_session: Option<String>,
    viewport: Viewport,
    playing: bool,
    speed_index: usize,
    frame_scheduled: bool,
    pending_seek: Option<Option<f64>>,
    last_seek_at: Instant,
    last_frame_at: Instant,
    last_jump_at: Instant,
    _live_tick: Task<()>,
    pace: Pace,
    lanes_scroll: ScrollHandle,
}

impl TimelineBar {
    pub fn new(state: Entity<AppState>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        // While an agent runs live the rail end advances once a second.
        // A timer does that; a per-frame callback would ask for a frame
        // redraw sixty times a second for nothing.
        let live_tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIVE_TICK).await;
                let alive = this.update(cx, |this, cx| {
                    let running = {
                        let st = this.state.read(cx);
                        st.is_live() && this.model.as_ref().is_some_and(|m| m.has_running())
                    };
                    if running {
                        if let Some(model) = &mut this.model {
                            model.timeline.tick(now());
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut view = TimelineBar {
            state: state.clone(),
            _subs: Vec::new(),
            model: None,
            focus_handle: cx.focus_handle(),
            rail_bounds: Rc::new(Cell::new(Bounds {
                origin: point(px(0.0), px(0.0)),
                size: gpui_kit::size(px(0.0), px(0.0)),
            })),
            hover: None,
            under: None,
            moment: cx.new(|_| Moment::new(state.clone())),
            drag: None,
            down_pos: None,
            down_session: None,
            viewport: Viewport::full(),
            playing: false,
            speed_index: 0,
            frame_scheduled: false,
            pending_seek: None,
            last_seek_at: Instant::now() - SEEK_FRAME,
            last_frame_at: Instant::now(),
            last_jump_at: Instant::now() - JUMP_FRAME,
            lanes_scroll: ScrollHandle::new(),
            _live_tick: live_tick,
            pace: Pace::default(),
        };
        view._subs.push(cx.observe(&view.moment, |_, _, cx| cx.notify()));
        view._subs.push(cx.subscribe(&state, |this, _state, signal, cx| this.on_signal(signal, cx)));
        view.sync_model(cx, true);
        view
    }

    fn on_signal(&mut self, signal: &Signal, cx: &mut Context<Self>) {
        match signal {
            Signal::Store(Change::Sessions | Change::Session(_) | Change::Transcript(_) | Change::Message { .. }) => {
                let take_in = |this: &mut Self, cx: &mut Context<Self>| {
                    if this.sync_model(cx, false) {
                        cx.notify();
                    }
                };
                pace::follow(self, |this| &mut this.pace, take_in, cx);
            }
            Signal::Active => {
                self.playing = false;
                self.hover = None;
                self.look_away(cx);
                self.drag = None;
                self.viewport = Viewport::full();
                self.sync_model(cx, true);
                cx.notify();
            }
            Signal::Pointed => cx.notify(),
            Signal::Playhead => {
                let live = self.state.read(cx).is_live();
                if live {
                    self.playing = false;
                    // The live edge re-anchors on the next render.
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// Rebuilds or extends the model from the current store snapshot.
    /// Returns whether anything on screen could have changed.
    fn sync_model(&mut self, cx: &mut Context<Self>, rebuild: bool) -> bool {
        let Some(root) = self.state.read(cx).active.clone() else {
            let had = self.model.is_some();
            self.model = None;
            return had;
        };
        let at = now();
        let st = self.state.read(cx);
        let family = st.family();
        match self.model.as_mut() {
            Some(model) if !rebuild => match model.update(&st.store, &family, &root, at) {
                Update::Unchanged => false,
                Update::Extended => true,
                Update::Rebuilt => {
                    self.model = Some(RailModel::build(&st.store, &family, &root, at));
                    true
                }
            },
            _ => {
                self.model = Some(RailModel::build(&st.store, &family, &root, at));
                true
            }
        }
    }

    fn is_empty(&self) -> bool {
        match &self.model {
            Some(model) => model.calls.is_empty() && model.users.is_empty(),
            None => true,
        }
    }

    fn seek_now(&mut self, to: Option<f64>, cx: &mut Context<Self>) {
        self.last_seek_at = Instant::now();
        self.pending_seek = None;
        self.state.update(cx, |state, cx| state.seek(to, cx));
    }

    /// One seek per frame while dragging: queue, apply on the next frame.
    fn seek_throttled(&mut self, to: Option<f64>, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_seek = Some(to);
        if self.last_seek_at.elapsed() >= SEEK_FRAME {
            self.seek_now(to, cx);
        } else {
            self.schedule_frame(window, cx);
        }
    }

    fn go_live(&mut self, cx: &mut Context<Self>) {
        self.playing = false;
        self.seek_now(None, cx);
    }

    fn step(&mut self, dir: i32, user_only: bool, cx: &mut Context<Self>) {
        let (target, live) = {
            let st = self.state.read(cx);
            (st.playhead, st.is_live())
        };
        let Some(model) = &self.model else { return };
        let end = model.timeline.end;
        let from = target.unwrap_or(end);
        let wanted: &[MarkKind] = if user_only { &[MarkKind::Prompt] } else { &[] };
        let picked = if dir < 0 {
            model.timeline.previous(from, wanted)
        } else if live && target.is_none() {
            None
        } else {
            model.timeline.next(from, wanted)
        };
        self.playing = false;
        match picked {
            Some(ix) => {
                if let Some(mark) = model.timeline.marks.get(ix as usize) {
                    self.seek_now(Some(mark.start.min(end)), cx);
                }
            }
            None => {
                if dir > 0 {
                    self.last_seek_at = Instant::now();
                    self.playing = false;
                }
            }
        }
    }

    fn toggle_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.playing {
            self.playing = false;
            cx.notify();
            return;
        }
        let Some(model) = &self.model else { return };
        let end = model.timeline.end;
        if end <= model.timeline.start {
            return;
        }
        let current = self.state.read(cx).playhead;
        if current.is_none() {
            self.seek_now(Some(model.timeline.start), cx);
        }
        self.playing = true;
        self.last_frame_at = Instant::now();
        self.last_jump_at = Instant::now() - JUMP_FRAME;
        self.schedule_frame(window, cx);
        cx.notify();
    }

    fn cycle_speed(&mut self, cx: &mut Context<Self>) {
        self.speed_index = (self.speed_index + 1) % SPEEDS.len();
        self.last_frame_at = Instant::now();
        cx.notify();
    }

    fn reset_view(&mut self, cx: &mut Context<Self>) {
        self.viewport = Viewport::full();
        cx.notify();
    }

    fn schedule_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.frame_scheduled {
            return;
        }
        self.frame_scheduled = true;
        let weak = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let _ = weak.update(cx, |this, cx| this.on_frame(window, cx));
        });
    }

    fn on_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.frame_scheduled = false;
        if let Some(to) = self.pending_seek.take() {
            self.seek_now(to, cx);
        }
        if self.playing {
            self.advance_playback(window, cx);
        }
    }

    fn advance_playback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (end, start, next_pos, head_gx) = {
            let Some(model) = &self.model else {
                self.playing = false;
                return;
            };
            let end = model.timeline.end;
            let start = model.timeline.start;
            let current = self.state.read(cx).playhead.unwrap_or(end);
            let motion = Settings::get(cx).effects.motion;
            let speed = SPEEDS[self.speed_index];
            let next_pos: Option<f64> = if motion {
                let dt = self.last_frame_at.elapsed().as_secs_f64() * 1_000.0;
                Some(current + dt * speed)
            } else if self.last_jump_at.elapsed() >= JUMP_FRAME {
                model
                    .timeline
                    .next(current, &[])
                    .and_then(|ix| model.timeline.marks.get(ix as usize))
                    .map_or(Some(end), |mark| Some(mark.start))
            } else {
                None
            };
            let head_gx = next_pos.map(|pos| model.timeline.scale.to_x(pos.max(start)));
            (end, start, next_pos, head_gx)
        };
        if !Settings::get(cx).effects.motion {
            // Jump mode waits between events.
            if self.last_jump_at.elapsed() < JUMP_FRAME && next_pos.is_none() {
                self.schedule_frame(window, cx);
                return;
            }
            if next_pos.is_some() {
                self.last_jump_at = Instant::now();
            }
        } else {
            self.last_frame_at = Instant::now();
        }
        match next_pos {
            Some(pos) if pos < end => {
                self.seek_now(Some(pos.max(start)), cx);
                // Keep the playhead on screen while it plays.
                if let Some(gx) = head_gx {
                    let view = self.viewport.clamped();
                    if gx < view.x0 || gx > view.x1() {
                        self.viewport = Viewport { x0: (gx - view.span * 0.15).max(0.0), span: view.span }.clamped();
                    }
                }
                self.schedule_frame(window, cx);
                cx.notify();
            }
            _ => {
                self.playing = false;
                self.seek_now(None, cx);
                cx.notify();
            }
        }
    }

    fn open_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (root, moment) = {
            let st = self.state.read(cx);
            (st.active.clone(), st.playhead)
        };
        let (Some(root), Some(moment), Some(model)) = (root, moment, &self.model) else {
            return;
        };
        let root_key = root.to_string();
        let Some(target) = restore_target(&model.users, &root_key, moment) else {
            return;
        };
        let session = root_key.clone();
        let message = target.message.clone();
        let description = format!(
            "Files go back to how they were at {} ({}). Nothing after that moment is kept. Messages stay in the chat.",
            clock(moment),
            if target.text.is_empty() { "the message at that moment".to_string() } else { target.text.clone() }
        );
        let state = self.state.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let state = state.clone();
            let session = session.clone();
            let message = message.clone();
            let description = description.clone();
            alert
                .title("Restore files")
                .description(description)
                .ok_text("Restore files")
                .cancel_text("Cancel")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    state.update(cx, |st, cx| {
                        let session = session.clone();
                        let message = message.clone();
                        st.call("restore files", cx, move |api| {
                            api.stage_revert(session.as_str(), message.as_str(), true)
                        });
                    });
                    true
                })
        });
    }
}

// ---------------------------------------------------------------------
// Pointer, wheel and keyboard handling.

impl TimelineBar {
    fn rail_size(&self) -> (f32, f32, f32, f32) {
        let b = self.rail_bounds.get();
        (f32::from(b.size.width), f32::from(b.size.height), f32::from(b.origin.x), f32::from(b.origin.y))
    }

    fn effective_view(&self, live: bool) -> Viewport {
        if live { self.viewport.anchored_live() } else { self.viewport.clamped() }
    }

    fn fraction_x(&self, pos: gpui_kit::Point<Pixels>) -> f32 {
        let (w, _, ox, _) = self.rail_size();
        if w <= 0.0 {
            return 0.0;
        }
        ((f32::from(pos.x) - ox) / w).clamp(0.0, 1.0)
    }

    fn global_x(&self, pos: gpui_kit::Point<Pixels>, live: bool) -> f32 {
        let view = self.effective_view(live);
        (view.x0 + self.fraction_x(pos) * view.span).clamp(0.0, 1.0)
    }

    fn lane_at(&self, pos: gpui_kit::Point<Pixels>, lane_count: usize) -> Option<usize> {
        let (_, h, _, oy) = self.rail_size();
        if lane_count == 0 || h <= 0.0 {
            return None;
        }
        let y = f32::from(pos.y) - oy;
        if y < NOTCH_H || y > h {
            return None;
        }
        let pitch = (h - NOTCH_H) / lane_count as f32;
        if pitch <= 0.0 {
            return None;
        }
        Some((((y - NOTCH_H) / pitch).floor() as usize).min(lane_count - 1))
    }

    /// Seeks to the pointer, snapped to nearby marks. The far right is live.
    fn seek_at(&mut self, pos: gpui_kit::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>, throttled: bool) {
        let live = self.state.read(cx).is_live();
        if live {
            // Leaving the anchored live view: keep the same window.
            self.viewport = self.effective_view(true);
        }
        let Some(model) = &self.model else { return };
        let gx = self.global_x(pos, false);
        if gx >= 0.995 {
            self.playing = false;
            if throttled {
                self.seek_throttled(None, window, cx);
            } else {
                self.seek_now(None, cx);
            }
            return;
        }
        let (w, _, _, _) = self.rail_size();
        let view = self.viewport.clamped();
        let reach = if w > 0.0 { (8.0 / w) * view.span } else { 0.01 };
        let snapped = model.timeline.snap(gx, reach);
        let to = snapped.clamp(model.timeline.start, model.timeline.end);
        let to = if to >= model.timeline.end { None } else { Some(to) };
        self.playing = false;
        if throttled {
            self.seek_throttled(to, window, cx);
        } else {
            self.seek_now(to, cx);
        }
    }

    fn hover_at(&mut self, pos: gpui_kit::Point<Pixels>) -> bool {
        let Some(model) = &self.model else {
            let had = self.hover.take().is_some();
            return had;
        };
        let live = false;
        let gx = self.global_x(pos, live);
        let Some(lane) = self.lane_at(pos, model.timeline.lanes.len()) else {
            return self.hover.take().is_some();
        };
        let (w, h, _ox, oy) = self.rail_size();
        let view = self.viewport.clamped();
        let reach = if w > 0.0 { (7.0 / w) * view.span } else { 0.01 };
        let Some(mark_ix) = model.timeline.hit(gx, lane as u32, reach) else {
            return self.hover.take().is_some();
        };
        let Some(mark) = model.timeline.marks.get(mark_ix as usize) else {
            return self.hover.take().is_some();
        };
        if mark.kind == MarkKind::Prompt {
            return self.hover.take().is_some();
        }
        let Some(call) = model.call(&mark.key).cloned() else {
            return self.hover.take().is_some();
        };
        let lane_rows = model.timeline.lanes.get(lane).map_or(1, |l| l.rows.max(1)) as f32;
        let pitch = (h - NOTCH_H) / model.timeline.lanes.len().max(1) as f32;
        let bar_h = (pitch / lane_rows - 3.0).clamp(2.0, 10.0);
        let row_top = oy + NOTCH_H + lane as f32 * pitch + mark.row as f32 * (pitch / lane_rows);
        let y = row_top - oy + (pitch / lane_rows - bar_h) / 2.0;
        let x_of = |g: f32| -> f32 { ((g - view.x0) / view.span.max(0.0001)) * w };
        let eff_end = call.end.unwrap_or(model.timeline.end);
        let x = x_of(model.timeline.scale.to_x(call.start)).max(0.0);
        let x1 = x_of(model.timeline.scale.to_x(eff_end));
        let next = Hover {
            key: call.key.clone(),
            title: call.label.clone(),
            agent: call.agent.clone(),
            start: call.start,
            end: call.end,
            error: call.error,
            x,
            y,
            w: (x1 - x).max(3.0),
            h: bar_h,
        };
        let changed = self.hover.as_ref().is_none_or(|h| h.key != next.key);
        self.hover = Some(next);
        changed
    }

    fn on_mouse_down(&mut self, event: &gpui_kit::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.button {
            gpui_kit::MouseButton::Middle => {
                self.drag = Some(Drag::Pan {
                    start_px: f32::from(event.position.x),
                    start_x0: self.viewport.clamped().x0,
                    went_live: false,
                });
                cx.stop_propagation();
            }
            gpui_kit::MouseButton::Left => {
                self.focus_handle.focus(window, cx);
                if event.click_count >= 2 {
                    self.reset_view(cx);
                    cx.stop_propagation();
                    return;
                }
                self.down_pos = Some(event.position);
                self.down_session = self
                    .lane_at(event.position, self.model.as_ref().map_or(0, |m| m.timeline.lanes.len()))
                    .and_then(|lane| {
                        let model = self.model.as_ref()?;
                        let gx = self.global_x(event.position, false);
                        let (w, _, _, _) = self.rail_size();
                        let view = self.viewport.clamped();
                        let reach = if w > 0.0 { (7.0 / w) * view.span } else { 0.01 };
                        let ix = model.timeline.hit(gx, lane as u32, reach)?;
                        let mark = model.timeline.marks.get(ix as usize)?;
                        let call = model.call(&mark.key)?;
                        Some(call.session.clone())
                    });
                self.drag = Some(Drag::Seek);
                self.hover = None;
                self.look_away(cx);
                self.seek_at(event.position, window, cx, false);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, event: &gpui_kit::MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let pan = match &self.drag {
            Some(Drag::Pan { start_px, start_x0, went_live }) => Some((*start_px, *start_x0, *went_live)),
            _ => None,
        };
        if let Some((start_px, start_x0, went_live)) = pan {
            let (w, _, _, _) = self.rail_size();
            if w <= 0.0 {
                return;
            }
            let view = self.viewport.clamped();
            let dx = f32::from(event.position.x) - start_px;
            let next_x0 = (start_x0 - (dx / w) * view.span).clamp(0.0, (1.0 - view.span).max(0.0));
            if !went_live && self.state.read(cx).is_live() {
                if let Some(Drag::Pan { went_live, .. }) = &mut self.drag {
                    *went_live = true;
                }
                let t = self.model.as_ref().map(|model| model.timeline.scale.to_time(next_x0));
                let end = self.model.as_ref().map_or(f64::INFINITY, |model| model.timeline.end);
                if let Some(t) = t {
                    self.playing = false;
                    self.seek_now(Some(t.min(end)), cx);
                }
            }
            self.viewport = Viewport { x0: next_x0, span: view.span };
            cx.notify();
            return;
        }
        match &self.drag {
            Some(Drag::Seek) => {
                self.seek_at(event.position, window, cx, true);
            }
            _ => {
                self.hover_at(event.position);
                let at = self.fraction_x(event.position) * self.rail_size().0;
                let time = |model: &RailModel| model.timeline.scale.to_time(self.global_x(event.position, false));
                self.under = self.model.as_ref().map(|model| (time(model), at));
                let time = self.under.map(|(time, _)| time);
                self.moment.update(cx, |moment, cx| moment.look(time, cx));
                cx.notify();
                let lanes = self.model.as_ref().map(|model| &model.timeline.lanes);
                let lane = lanes.and_then(|lanes| lanes.get(self.lane_at(event.position, lanes.len())?));
                let agent = lane.map(|lane| Id::from(lane.id.as_str()));
                self.state.update(cx, |state, cx| state.point_at(agent, cx));
            }
        }
    }

    fn on_mouse_up(&mut self, event: &gpui_kit::MouseUpEvent, cx: &mut Context<Self>) {
        match event.button {
            gpui_kit::MouseButton::Left => {
                if matches!(self.drag, Some(Drag::Seek)) {
                    if let Some(pending) = self.pending_seek.take() {
                        self.seek_now(pending, cx);
                    }
                    let near = self.down_pos.is_some_and(|down| {
                        (f32::from(event.position.x) - f32::from(down.x)).abs() < 5.0
                            && (f32::from(event.position.y) - f32::from(down.y)).abs() < 5.0
                    });
                    if near && let Some(session) = self.down_session.take() {
                        let id = Id::from(session.as_str());
                        self.state.update(cx, |state, cx| state.focus_on(Some(id), cx));
                    }
                }
                self.drag = None;
                self.down_pos = None;
                self.down_session = None;
            }
            gpui_kit::MouseButton::Middle => {
                self.drag = None;
            }
            _ => {}
        }
    }

    fn on_scroll(&mut self, event: &gpui_kit::ScrollEvent, cx: &mut Context<Self>) {
        let dy: f32 = match event.delta {
            gpui_kit::ScrollDelta::Lines(p) => p.y,
            gpui_kit::ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
        };
        if dy == 0.0 {
            return;
        }
        // With more agents than fit, the plain wheel belongs to the list of lanes.
        let overflows = self.lanes_scroll.max_offset().y > px(1.0);
        if overflows && !event.modifiers.shift && !event.modifiers.secondary(cx) {
            return;
        }
        let live = self.state.read(cx).is_live();
        let view = self.effective_view(live);
        if event.modifiers.shift {
            let next_x0 = (view.x0 + dy * view.span * 0.05).clamp(0.0, (1.0 - view.span).max(0.0));
            self.viewport = Viewport { x0: next_x0, span: view.span };
            if live && let Some(model) = &self.model {
                let t = model.timeline.scale.to_time(next_x0);
                self.playing = false;
                self.seek_now(Some(t.min(model.timeline.end)), cx);
            }
        } else {
            let frac = self.fraction_x(event.position);
            let anchor_x = view.x0 + frac * view.span;
            let factor = 0.85f32.powf(dy);
            let span = (view.span * factor).clamp(MIN_SPAN, 1.0);
            self.viewport = Viewport { x0: anchor_x - frac * span, span }.clamped();
            if live {
                self.viewport = self.viewport.anchored_live();
            }
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn on_key_down(&mut self, event: &gpui_kit::KeyDownEvent, cx: &mut Context<Self>) {
        let user_only = event.keystroke.modifiers.shift;
        let handled = match event.keystroke.key.as_str() {
            "left" => {
                self.step(-1, user_only, cx);
                true
            }
            "right" => {
                self.step(1, user_only, cx);
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }
}

// ---------------------------------------------------------------------
// Canvas painting. The prepaint pass turns the visible slice of the
// timeline into quads and text; the paint pass only executes them.

struct PaintSnapshot {
    timeline: Timeline,
    /// (start, is the lead session)
    users: Vec<(f64, bool)>,
    view: (f32, f32),
    moment: Option<f64>,
    hover_key: Option<String>,
    /// The lane of the agent under the pointer. The others step back.
    pointed: Option<usize>,
    palette: Palette,
}

enum Op {
    Quad(Bounds<Pixels>, Hsla, f32),
    Text(String, gpui_kit::Point<Pixels>, Hsla, f32),
}

fn kind_color(kind: MarkKind, p: &Palette) -> Hsla {
    // Tool colours come from the palette's tool role; errors keep theirs.
    match kind {
        MarkKind::Error => p.coral,
        MarkKind::Permission => p.amber,
        MarkKind::Read => p.tool(ToolKind::Read),
        MarkKind::Search => p.tool(ToolKind::Search),
        MarkKind::Edit | MarkKind::Writing => p.tool(ToolKind::Edit),
        MarkKind::Shell => p.tool(ToolKind::Shell),
        MarkKind::Verify | MarkKind::Finished => p.tool(ToolKind::Verify),
        MarkKind::Web => p.tool(ToolKind::Web),
        MarkKind::Agent => p.tool(ToolKind::Agent),
        MarkKind::Compaction | MarkKind::Prompt | MarkKind::Thinking => p.tool(ToolKind::Other),
    }
}

fn build_ops(snap: &PaintSnapshot, bounds: Bounds<Pixels>) -> Vec<Op> {
    let tl = &snap.timeline;
    let p = &snap.palette;
    let (vx0, vx1) = snap.view;
    let span = (vx1 - vx0).max(0.0001);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let ox = f32::from(bounds.origin.x);
    let oy = f32::from(bounds.origin.y);
    if w <= 0.0 || h <= 0.0 || tl.lanes.is_empty() {
        return Vec::new();
    }
    let x_of = |g: f32| -> f32 { ox + ((g - vx0) / span) * w };
    let lanes_top = oy + NOTCH_H;
    let lanes_h = (h - NOTCH_H).max(1.0);
    let pitch = lanes_h / tl.lanes.len() as f32;
    let mut ops: Vec<Op> = Vec::new();
    let back = |lane: usize, color: Hsla| match snap.pointed {
        Some(pointed) if pointed != lane => color.opacity(0.3),
        _ => color,
    };
    let quad = |ops: &mut Vec<Op>, x: f32, y: f32, qw: f32, qh: f32, color: Hsla, radius: f32| {
        if qw > 0.0 && qh > 0.0 {
            ops.push(Op::Quad(
                Bounds { origin: point(px(x), px(y)), size: gpui_kit::size(px(qw), px(qh)) },
                color,
                radius,
            ));
        }
    };
    // Lane tracks, with a small square where a subagent finished.
    for (i, lane) in tl.lanes.iter().enumerate() {
        let y = lanes_top + i as f32 * pitch + pitch / 2.0 - 1.0;
        let x0 = x_of(tl.scale.to_x(lane.started)).max(ox);
        let end_t = lane.ended.unwrap_or(tl.end);
        let x1 = x_of(tl.scale.to_x(end_t)).min(ox + w);
        quad(&mut ops, x0, y, x1 - x0, 2.0, if snap.pointed == Some(i) { p.line_strong } else { p.line }, 0.0);
        if let Some(ended) = lane.ended {
            let ex = x_of(tl.scale.to_x(ended));
            if ex >= ox && ex <= ox + w {
                let r = (pitch * 0.45).min(7.0);
                quad(
                    &mut ops,
                    ex - r / 2.0,
                    lanes_top + i as f32 * pitch + (pitch - r) / 2.0,
                    r,
                    r,
                    back(i, p.muted),
                    0.0,
                );
            }
        }
    }
    // Activity bars. The scene merges neighbours closer than 2 px.
    let moment = snap.moment;
    for bar in tl.visible(vx0, vx1, w) {
        if bar.kind == MarkKind::Prompt {
            continue;
        }
        let Some(mark) = tl.marks.get(bar.mark as usize) else { continue };
        let rows = tl.lanes.get(bar.lane as usize).map_or(1, |l| l.rows.max(1)) as f32;
        let bar_h = ((pitch / rows) - 3.0).clamp(2.0, 10.0);
        let y = lanes_top + bar.lane as f32 * pitch + bar.row as f32 * (pitch / rows) + ((pitch / rows) - bar_h) / 2.0;
        let bx0 = x_of(bar.x0);
        let mut bx1 = x_of(bar.x1);
        if bx1 <= bx0 {
            bx1 = bx0 + 2.0;
        }
        let mut color = back(bar.lane as usize, kind_color(bar.kind, p));
        if moment.is_some_and(|m| mark.start > m) {
            color = color.opacity(0.35);
        }
        quad(&mut ops, bx0, y, bx1 - bx0, bar_h, color, 0.0);
        if snap.hover_key.as_deref() == Some(mark.key.as_str()) {
            let t = 1.0;
            quad(&mut ops, bx0 - t, y - t, bx1 - bx0 + 2.0 * t, t, p.text, 0.0);
            quad(&mut ops, bx0 - t, y + bar_h, bx1 - bx0 + 2.0 * t, t, p.text, 0.0);
            quad(&mut ops, bx0 - t, y, t, bar_h, p.text, 0.0);
            quad(&mut ops, bx1, y, t, bar_h, p.text, 0.0);
        }
    }
    // Folded pauses: a thin break with its length written over it.
    for gap in tl.scale.gaps() {
        let gx = (gap.x0 + gap.x1) / 2.0;
        if gx < vx0 || gx > vx1 {
            continue;
        }
        let cxp = x_of(gx);
        quad(&mut ops, cxp - 1.0, lanes_top, 2.0, lanes_h, p.faint, 0.0);
        let label = duration_label(gap.to - gap.from);
        let text_w = label.chars().count() as f32 * 6.0;
        if (gap.x1 - gap.x0) / span * w > text_w + 8.0 {
            let tx = (cxp - text_w / 2.0).clamp(ox, ox + w - text_w);
            ops.push(Op::Text(label, point(px(tx), px(lanes_top + 2.0)), p.faint, 9.5));
        }
    }
    // User messages as notches along the top of the rail.
    for (start, lead) in &snap.users {
        let gx = tl.scale.to_x(*start);
        if gx < vx0 || gx > vx1 {
            continue;
        }
        let mut color = if *lead { p.text } else { p.muted };
        if moment.is_some_and(|m| *start > m) {
            color = color.opacity(0.4);
        }
        quad(&mut ops, x_of(gx) - 1.0, oy + 1.0, 2.0, NOTCH_H - 2.0, color, 0.0);
    }
    // Playhead. The transport row says what time it is.
    let head_gx = moment.map_or(1.0, |moment| tl.scale.to_x(moment));
    if head_gx >= vx0 - 0.001 && head_gx <= vx1 + 0.001 {
        let hx = x_of(head_gx).clamp(ox, ox + w - 2.0);
        quad(&mut ops, hx, oy, 2.0, h, p.text, 0.0);
    }
    ops
}

/// The row of times below the lanes.
fn build_ticks(snap: &PaintSnapshot, bounds: Bounds<Pixels>) -> Vec<Op> {
    let (from, to) = snap.view;
    let (w, ox, oy) = (f32::from(bounds.size.width), f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    if w <= 0.0 {
        return Vec::new();
    }
    let ticks = snap.timeline.ticks(from, to, w).into_iter().map(|tick| {
        let text_w = tick.label.chars().count() as f32 * 6.2;
        let x = ox + ((tick.x - from) / (to - from).max(0.0001)) * w - text_w / 2.0;
        let at = point(px(x.clamp(ox, (ox + w - text_w).max(ox))), px(oy + 3.0));
        Op::Text(tick.label, at, snap.palette.faint, 10.5)
    });
    ticks.collect()
}

/// Every step in one row, for the folded timeline.
fn build_brief(snap: &PaintSnapshot, bounds: Bounds<Pixels>) -> Vec<Op> {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let quad = |x: f32, y: f32, w: f32, h: f32, color: Hsla| {
        Op::Quad(Bounds { origin: point(px(x), px(y)), size: gpui_kit::size(px(w), px(h)) }, color, 0.0)
    };
    let mut ops = vec![quad(ox, oy + h / 2.0 - 1.0, w, 2.0, snap.palette.line)];
    for bar in snap.timeline.visible(0.0, 1.0, w).into_iter().filter(|bar| bar.kind != MarkKind::Prompt) {
        let wide = ((bar.x1 - bar.x0) * w).max(2.0);
        ops.push(quad(ox + bar.x0 * w, oy + h / 2.0 - 4.0, wide, 8.0, kind_color(bar.kind, &snap.palette)));
    }
    let head = snap.moment.map_or(1.0, |moment| snap.timeline.scale.to_x(moment)).clamp(0.0, 1.0);
    ops.push(quad(ox + head * (w - 2.0), oy, 2.0, h, snap.palette.text));
    ops
}

fn paint_ops(ops: Vec<Op>, _bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui_kit::App) {
    for op in ops {
        match op {
            Op::Quad(rect, color, radius) => {
                window.paint_quad(fill(rect, color).corner_radii(px(radius)));
            }
            Op::Text(text, at, color, size) => {
                let font = window.text_style().font();
                let run = gpui_kit::TextRun {
                    len: text.len(),
                    font,
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(text.into(), px(size), &[run], None);
                let _ = line.paint(at, px(size * 1.4), gpui_kit::TextAlign::Left, None, window, cx);
            }
        }
    }
}

impl Render for TimelineBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.model.is_none() && self.state.read(cx).active.is_some() {
            self.sync_model(cx, true);
        }
        let (live, moment, root_key) = {
            let st = self.state.read(cx);
            (st.is_live(), st.playhead, st.active.as_ref().map(|a| a.to_string()))
        };
        if live {
            self.viewport = self.viewport.anchored_live();
        }
        if self.is_empty() {
            return div()
                .size_full()
                .bg(p.raised)
                .border_t_1()
                .border_color(p.line)
                .flex()
                .items_center()
                .justify_center()
                .child(div().text_sm().text_color(p.faint).child("Nothing here yet. Activity will appear here."));
        }
        self.schedule_frame_if_needed(window, cx);
        let model = self.model.as_ref().expect("non-empty model checked above");
        let pointed = self.state.read(cx).pointed.as_ref().map(AsRef::as_ref);
        let pointed = pointed.and_then(|id: &str| model.timeline.lanes.iter().position(|lane| *lane.id == *id));
        let view = self.effective_view(live);
        let snapshot = PaintSnapshot {
            timeline: model.timeline.clone(),
            users: model.users.iter().map(|u| (u.start, root_key.as_deref() == Some(u.session.as_str()))).collect(),
            view: (view.x0, view.x1()),
            moment,
            hover_key: self.hover.as_ref().map(|h| h.key.clone()),
            pointed,
            palette: p,
        };
        let folded = Settings::get(cx).timeline_folded;
        let can_restore = moment.is_some()
            && root_key
                .as_deref()
                .is_some_and(|root| model.users.iter().any(|u| u.session == root && u.start <= moment.unwrap_or(0.0)));
        let (start, end) = (model.timeline.start, model.timeline.end);
        let lanes: Vec<_> = model.timeline.lanes.iter().map(|lane| (lane.id.clone(), lane.title.clone())).collect();
        let snapshot = Rc::new(snapshot);
        let transport = self.transport(folded.then(|| snapshot.clone()), (start, moment, end), can_restore, p, cx);
        let bar = div()
            .size_full()
            .overflow_hidden()
            .bg(p.raised)
            .flex()
            .flex_col()
            .capture_any_mouse_up(cx.listener(|this, event, _, cx| this.on_mouse_up(event, cx)))
            .child(transport);
        if folded {
            return bar;
        }
        let cell = self.rail_bounds.clone();
        let drawn = snapshot.clone();
        let rail = canvas(
            move |bounds, _window, _cx| {
                cell.set(bounds);
                build_ops(&drawn, bounds)
            },
            |bounds, ops, window, cx| paint_ops(ops, bounds, window, cx),
        )
        .size_full();
        let ticks = canvas(
            move |bounds, _window, _cx| build_ticks(&snapshot, bounds),
            |bounds, ops, window, cx| paint_ops(ops, bounds, window, cx),
        )
        .size_full();
        let hover_card = self.hover_card(&p);
        let moment_card = self.moment_card(start, p, cx);
        let under = self.under.filter(|_| self.drag.is_none()).map(|(_, at)| at);
        // Narrow windows drop the agents' names so the rail keeps a usable width.
        let named = f32::from(window.viewport_size().width) >= 960.0;
        let lanes_h = NOTCH_H + LANE_H * lanes.len() as f32;
        let names = div().w(px(LABELS_W)).flex_none().pt(px(NOTCH_H)).children(lanes.into_iter().enumerate().map(
            |(ix, (id, title))| {
                let state = self.state.read(cx);
                let session = state.store.session(&id);
                let known = session.is_some();
                let color = session.map_or(p.faint, |session| p.run(session.run));
                let picked = state.shown().is_some_and(|shown| **shown == *id);
                // Four agents called "coder" tell nothing apart. Their task does.
                let task = session.and_then(|session| session.info.title.clone()).filter(|title| !title.is_empty());
                let title = if ix == 0 { "Lead".to_owned() } else { task.unwrap_or(title) };
                let tip = gpui_kit::SharedString::from(title.clone());
                div()
                    .id(gpui_kit::SharedString::from(format!("timeline-lane-{id}")))
                    .h(px(LANE_H))
                    .px_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(p.corners.small)
                    .text_size(px(12.5))
                    .text_color(if picked { p.text } else { p.muted })
                    .child(div().size(px(7.)).flex_none().rounded_full().bg(color))
                    .child(div().min_w_0().truncate().child(title))
                    .when(known, |row| {
                        row.role(gpui_kit::Role::Button)
                            .aria_label(tip.clone())
                            .aria_selected(picked)
                            .tab_index(0)
                            .focus_visible(|row| row.bg(p.lifted).text_color(p.text))
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            })
                            .cursor_pointer()
                            .hover(|row| row.bg(p.lifted))
                            .when(pointed == Some(ix), |row| row.bg(p.lifted).text_color(p.text))
                            .on_hover(super::pointing(&self.state, Id::from(id.as_ref())))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = (ix > 0).then(|| Id::from(id.as_ref()));
                                this.state.update(cx, |state, cx| state.focus_on(id, cx));
                            }))
                    })
            },
        ));
        let rail_div = div()
            .id("timeline-rail")
            .relative()
            .h(px(lanes_h))
            .min_h_full()
            .flex_1()
            .min_w_0()
            .track_focus(&self.focus_handle)
            .tab_index(0)
            .on_any_mouse_down(cx.listener(|this, event, window, cx| this.on_mouse_down(event, window, cx)))
            .on_mouse_move(cx.listener(|this, event, window, cx| this.on_mouse_move(event, window, cx)))
            .capture_any_mouse_up(cx.listener(|this, event, _, cx| this.on_mouse_up(event, cx)))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if *over {
                    return;
                }
                this.hover = None;
                this.look_away(cx);
                cx.notify();
                this.state.update(cx, |state, cx| state.point_at(None, cx));
            }))
            .on_scroll(cx.listener(|this, event, _, cx| this.on_scroll(event, cx)))
            .on_key_down(cx.listener(|this, event, _, cx| this.on_key_down(event, cx)))
            .child(div().h(px(lanes_h)).child(rail))
            .when_some(under, |rail, at| {
                rail.child(div().absolute().top_0().bottom_0().left(px(at)).w(px(1.0)).bg(p.line_strong))
            })
            .when_some(hover_card, |rail, card| rail.child(deferred(card)))
            .children(moment_card);
        bar.child(
            div()
                .id("timeline-lanes")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.lanes_scroll)
                .pl_3()
                .pr_4()
                .child(div().flex().min_h_full().gap_2().when(named, |row| row.child(names)).child(rail_div)),
        )
        .child(
            div()
                .h(px(TICKS_H))
                .flex_none()
                .pl_3()
                .pr_4()
                .flex()
                .gap_2()
                .when(named, |row| row.child(div().w(px(LABELS_W)).flex_none()))
                .child(div().flex_1().min_w_0().child(ticks)),
        )
    }
}

impl TimelineBar {
    /// Step, play and speed on the left, what time it is, then live and fold. Folded, the steps show in between.
    fn transport(
        &self,
        brief: Option<Rc<PaintSnapshot>>,
        (start, moment, end): (f64, Option<f64>, f64),
        can_restore: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let live = moment.is_none();
        let folded = brief.is_some();
        let button = |id: &'static str, icon: IconName, tip: &'static str| {
            Button::new(id).ghost().small().icon(Icon::new(icon)).tooltip(tip)
        };
        div()
            .h(px(BAR_H))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .child(
                button("timeline-prev", IconName::SkipBack, "Previous step")
                    .on_click(cx.listener(|this, _, _, cx| this.step(-1, false, cx))),
            )
            .child(
                if self.playing {
                    button("timeline-play", IconName::Pause, "Pause")
                } else {
                    button("timeline-play", IconName::Play, "Play from here")
                }
                .on_click(cx.listener(|this, _, window, cx| this.toggle_play(window, cx))),
            )
            .child(
                button("timeline-next", IconName::SkipForward, "Next step")
                    .on_click(cx.listener(|this, _, _, cx| this.step(1, false, cx))),
            )
            .child(
                Button::new("timeline-speed")
                    .ghost()
                    .small()
                    .label(format!("{}x", SPEEDS[self.speed_index] as i32))
                    .tooltip("Playback speed")
                    .on_click(cx.listener(|this, _, _, cx| this.cycle_speed(cx))),
            )
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .flex()
                    .gap_1()
                    .text_sm()
                    .child(elapsed(moment.unwrap_or(end) - start))
                    .child(div().text_color(p.muted).child(format!("of {}", elapsed(end - start)))),
            )
            .child(match brief {
                Some(snapshot) => div().flex_1().min_w_0().h(px(18.)).px_2().child(
                    canvas(
                        move |bounds, _window, _cx| build_brief(&snapshot, bounds),
                        |bounds, ops, window, cx| paint_ops(ops, bounds, window, cx),
                    )
                    .size_full(),
                ),
                None => div().flex_1(),
            })
            .when(can_restore, |row| {
                row.child(
                    Button::new("timeline-restore")
                        .ghost()
                        .small()
                        .label("Restore files")
                        .tooltip("Restore files to the moment shown")
                        .on_click(cx.listener(|this, _, window, cx| this.open_restore(window, cx))),
                )
            })
            .child(
                Button::new("timeline-live")
                    .when(live, |button| button.ghost())
                    .small()
                    .label(if live { "Live" } else { "Back to live" })
                    .tooltip("Go to the latest moment")
                    .on_click(cx.listener(|this, _, _, cx| this.go_live(cx))),
            )
            .child(
                button(
                    "timeline-fold",
                    if folded { IconName::ChevronUp } else { IconName::ChevronDown },
                    if folded { "Unfold the timeline" } else { "Fold the timeline" },
                )
                .on_click(|_, _, cx| {
                    Settings::change(cx, |settings| settings.timeline_folded = !settings.timeline_folded)
                }),
            )
    }

    fn schedule_frame_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Live running advances on the one-second timer in `new`, not per frame.
        let needed = self.playing || self.pending_seek.is_some();
        if needed {
            self.schedule_frame(window, cx);
        }
    }

    fn look_away(&mut self, cx: &mut Context<Self>) {
        self.under = None;
        self.moment.update(cx, |moment, cx| moment.look(None, cx));
    }

    /// The tree at the moment under the pointer, over the timeline.
    fn moment_card(&self, start: f64, p: Palette, cx: &App) -> Option<impl IntoElement + use<>> {
        let (time, at) = self.under.filter(|_| self.drag.is_none())?;
        let (picture, said) = self.moment.read(cx).seen()?;
        let rail = self.rail_bounds.get();
        let (wide, high) = moment::SIZE;
        let card = v_flex()
            .p_1()
            .gap_1()
            .bg(p.raised)
            .border_1()
            .border_color(p.line_strong)
            .rounded(p.corners.normal)
            .child(img(picture).w(px(wide)).h(px(high)))
            .child(
                h_flex()
                    .px_1()
                    .gap_2()
                    .text_xs()
                    .child(div().font_medium().text_color(p.text).child(elapsed(time - start)))
                    .child(div().truncate().text_color(p.muted).child(said)),
            );
        // Above the row of buttons, which stays in reach.
        let corner = point(rail.origin.x + px(at - wide / 2.0 - 5.0), rail.origin.y - px(BAR_H + 6.0));
        let anchored = anchored().position(corner).anchor(Anchor::BottomLeft).snap_to_window_with_margin(px(8.0));
        Some(deferred(anchored.child(card)).with_priority(1))
    }

    fn hover_card(&self, p: &Palette) -> Option<gpui_kit::AnyElement> {
        let hover = self.hover.as_ref()?;
        if self.drag.is_some() {
            return None;
        }
        let (w, _, _, _) = self.rail_size();
        let card_w = 232.0;
        let mut left = hover.x + hover.w + 10.0;
        if w > card_w && left + card_w > w {
            left = (hover.x - card_w - 10.0).max(0.0);
        }
        let mut top = hover.y - 40.0;
        if top < 0.0 {
            top = hover.y + hover.h + 6.0;
        }
        let dur = match hover.end {
            Some(end) => duration_label(end - hover.start),
            None => "still running".to_string(),
        };
        let line2 = if hover.error {
            format!("{} \u{00b7} {} \u{00b7} {} \u{00b7} failed", hover.agent, clock(hover.start), dur)
        } else {
            format!("{} \u{00b7} {} \u{00b7} {}", hover.agent, clock(hover.start), dur)
        };
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(card_w))
                .bg(p.raised)
                .border_1()
                .border_color(p.line_strong)
                .rounded(p.corners.normal)
                .px_2()
                .py_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().truncate().text_xs().font_medium().text_color(p.text).child(hover.title.clone()))
                .child(div().truncate().text_xs().text_color(p.muted).child(line2))
                .into_any_element(),
        )
    }
}

// ---------------------------------------------------------------------
// Tests run against a real Store seeded and driven by the demo script.

#[cfg(test)]
mod tests {
    use super::*;
    use banyan_client::demo;

    const T0: f64 = 1_788_000_000_000.0;

    fn seeded() -> (Store, Vec<Id>, Id) {
        let seed = demo::seed(T0);
        let mut store = Store::default();
        store.set_sessions(seed.sessions.clone());
        for (id, messages) in &seed.messages {
            store.set_messages(id, messages.clone(), None);
        }
        let root = seed.active.clone();
        let family = family_of(&store, &root);
        (store, family, root)
    }

    fn family_of(store: &Store, root: &Id) -> Vec<Id> {
        let mut family: Vec<Id> = vec![root.clone()];
        let mut ix = 0;
        while ix < family.len() {
            let children: Vec<Id> =
                store.children(family[ix].as_ref()).iter().map(|child| child.info.id.clone()).collect();
            family.extend(children.into_iter().filter(|child| !family.contains(child)).collect::<Vec<_>>());
            ix += 1;
        }
        family
    }

    fn applied(beats: usize) -> (Store, Vec<Id>, Id, f64) {
        let (mut store, family, root) = seeded();
        let beats_all = demo::script(T0);
        let mut waited: f64 = 0.0;
        for beat in beats_all.iter().take(beats) {
            waited += beat.after as f64;
            store.apply(&beat.event);
        }
        (store, family, root, T0 + waited + 60_000.0)
    }

    #[test]
    fn transcripts_to_lanes_and_marks() {
        let (store, family, root) = seeded();
        let model = RailModel::build(&store, &family, &root, T0 + 3_600_000.0);
        assert!(family.len() >= 4, "seed family has lead plus subagents");
        assert_eq!(model.timeline.lanes.len(), family.len().min(MAX_LANES));
        assert_eq!(model.timeline.lanes[0].id, root.to_string(), "lead lane on top");
        assert!(!model.calls.is_empty());
        assert!(!model.users.is_empty());
        assert!(model.calls.iter().any(|c| c.kind == ToolKind::Agent), "task calls are on the rail");
        assert!(
            model.calls.iter().any(|c| c.label.starts_with("Edited ")),
            "edits carry their file: {:?}",
            model.calls.iter().map(|c| c.label.as_str()).collect::<Vec<_>>()
        );
        assert!(model.timeline.marks.iter().any(|m| m.kind == MarkKind::Prompt), "user messages are marks");
        assert!(model.timeline.marks.iter().any(|m| m.lane == 0), "lead lane has marks");
        let lead_users: Vec<&UserMark> = model.users.iter().filter(|u| u.session == root.to_string()).collect();
        assert!(!lead_users.is_empty());
        assert!(model.calls.iter().all(|c| c.start > 0.0));
    }

    #[test]
    fn incremental_update_matches_rebuild() {
        let (store, family, root) = seeded();
        let mut model = RailModel::build(&store, &family, &root, T0 + 60_000.0);
        let (store2, family2, root2, at2) = applied(60);
        assert_eq!(model.update(&store2, &family2, &root2, at2), Update::Extended);
        let rebuilt = RailModel::build(&store2, &family2, &root2, at2);
        let summarize = |m: &RailModel| -> Vec<(String, f64, Option<f64>, bool, String)> {
            let mut rows: Vec<(String, f64, Option<f64>, bool, String)> =
                m.calls.iter().map(|c| (c.key.clone(), c.start, c.end, c.error, c.label.clone())).collect();
            rows.sort_by(|a, b| a.0.cmp(&b.0));
            rows
        };
        assert_eq!(summarize(&model), summarize(&rebuilt));
        assert_eq!(model.users, rebuilt.users);
        assert_eq!(model.timeline.marks.len(), rebuilt.timeline.marks.len());
        assert_eq!(
            model.timeline.lanes.iter().map(|l| l.title.clone()).collect::<Vec<_>>(),
            rebuilt.timeline.lanes.iter().map(|l| l.title.clone()).collect::<Vec<_>>()
        );
        // Further script activity still folds in the same way.
        let (store3, family3, root3, at3) = applied(400);
        model.update(&store3, &family3, &root3, at3);
        let rebuilt3 = RailModel::build(&store3, &family3, &root3, at3);
        assert_eq!(summarize(&model), summarize(&rebuilt3));
        assert_eq!(model.timeline.marks.len(), rebuilt3.timeline.marks.len());
        assert_eq!(
            model.timeline.marks.iter().filter(|m| m.kind == MarkKind::Prompt).count(),
            rebuilt3.timeline.marks.iter().filter(|m| m.kind == MarkKind::Prompt).count()
        );
    }

    #[test]
    fn labels_and_check_flags() {
        let edit = serde_json::json!({"filePath": "src/auth.ts"});
        assert_eq!(tool_label("edit", Some(&edit)), "Edited src/auth.ts");
        let bash = serde_json::json!({"command": "bun test src/auth"});
        assert_eq!(tool_label("bash", Some(&bash)), "Ran bun test src/auth");
        assert!(is_check("bash", Some(&bash)));
        assert!(!is_check("read", Some(&edit)));
        assert!(is_check("test", None));
    }

    #[test]
    fn restore_message_choice() {
        let users = vec![
            UserMark { session: "lead".into(), message: "m1".into(), start: 100.0, text: "first".into() },
            UserMark { session: "lead".into(), message: "m2".into(), start: 200.0, text: "second".into() },
            UserMark { session: "child".into(), message: "c1".into(), start: 250.0, text: "child prompt".into() },
            UserMark { session: "lead".into(), message: "m3".into(), start: 300.0, text: "third".into() },
        ];
        assert_eq!(restore_target(&users, "lead", 50.0), None);
        assert_eq!(restore_target(&users, "lead", 100.0).map(|u| u.message.as_str()), Some("m1"));
        assert_eq!(restore_target(&users, "lead", 260.0).map(|u| u.message.as_str()), Some("m2"));
        assert_eq!(restore_target(&users, "lead", 300.0).map(|u| u.message.as_str()), Some("m3"));
        assert_eq!(restore_target(&users, "lead", 9_999.0).map(|u| u.message.as_str()), Some("m3"));
        assert_eq!(restore_target(&users, "child", 9_999.0).map(|u| u.message.as_str()), Some("c1"));
    }

    #[test]
    fn restore_message_from_seed() {
        let (store, family, root) = seeded();
        let model = RailModel::build(&store, &family, &root, T0 + 3_600_000.0);
        let lead: Vec<&UserMark> = model.users.iter().filter(|u| u.session == root.to_string()).collect();
        assert!(!lead.is_empty(), "seed lead has a user message");
        let last = lead[lead.len() - 1];
        let moment = last.start + 1.0;
        let chosen =
            restore_target(&model.users, root.as_ref(), moment).expect("a lead message at or before the moment exists");
        assert_eq!(chosen.message, last.message);
    }
}
