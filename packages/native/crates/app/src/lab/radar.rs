//! Conflict radar: agents around the rim, the files they share in the middle, and what to tell whom.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::Duration;

use banyan_client::lab::radar::{
    self as logic, Fact, Finding, Hold, Key, Kind, Links, Plan, Report, Scope, Spot, Trace, file_name,
};
use banyan_client::{Api, Change, Id, Millis};
use banyan_scene::math::v2;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, ElementId, Entity, FocusHandle, Hsla, KeyDownEvent, PathBuilder, Pixels,
    SharedString, Subscription, Task, WeakEntity, Window, canvas, div, point, px,
};
use serde::{Deserialize, Serialize};

use super::{Badge, Feature, Lab, Nudge, Running, Tone};
use crate::paint::{Shapes, mix};
use crate::settings::Settings;
use crate::state::{AppState, Connection, Signal, now};
use crate::theme::Palette;
use crate::words::duration;

const ID: &str = "radar";
/// Streaming text brings many events a second; one look per interval is enough.
const SETTLE: Duration = Duration::from_millis(250);
const TICK: Duration = Duration::from_secs(1);
const FRAME: Duration = Duration::from_millis(50);
const TURN: f64 = 7_000.0;
/// Below this width the findings go under the radar.
const WIDE: f32 = 860.0;

pub const FEATURE: Feature = Feature {
    id: ID,
    name: "Conflict radar",
    about: "Warns when two agents head for the same file, or when one works from a copy that another has changed.",
    icon: "radar",
    key: "alt-r",
    start,
};

fn start(state: Entity<AppState>, lab: WeakEntity<Lab>, _: &mut Window, cx: &mut App) -> Running {
    let view = cx.new(|cx| Radar::new(state, lab, cx));
    super::focus_with(ID, view.read(cx).focus.clone(), cx);
    Running::new(view, |view: &Radar, _| {
        let worst = view.report.findings.first()?;
        Some(Badge { count: view.report.findings.len(), tone: tone(worst.kind) })
    })
}

fn tone(kind: Kind) -> Tone {
    match kind {
        Kind::StaleEditing | Kind::StaleEdited => Tone::Bad,
        Kind::Reserved | Kind::StaleCopy | Kind::BothEdited => Tone::Warn,
        Kind::StaleReader | Kind::Heading | Kind::Depends | Kind::Merge => Tone::Info,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Agent(Id),
    File(Key),
}

impl Pick {
    fn is_in(&self, finding: &Finding) -> bool {
        match self {
            Self::Agent(id) => finding.who == *id || finding.other == *id,
            Self::File(key) => finding.file == *key || finding.other_file.as_ref() == Some(key),
        }
    }
}

/// What stays between runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    kept: BTreeMap<String, Hold>,
}

impl Options {
    fn get(cx: &App) -> Self {
        let saved = Settings::get(cx).lab_options.get(ID).cloned();
        saved.and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
    }

    fn save(&self, cx: &mut App) {
        if let Ok(value) = serde_json::to_value(self) {
            Settings::change(cx, |settings| {
                settings.lab_options.insert(ID.to_owned(), value);
            });
        }
    }
}

pub struct Radar {
    state: Entity<AppState>,
    lab: WeakEntity<Lab>,
    focus: FocusHandle,
    sweep: Entity<Sweep>,
    traces: Vec<Trace>,
    changed: HashSet<Id>,
    links: Links,
    /// Folders whose code map was asked for, so a missing one is asked for once.
    asked: HashSet<String>,
    kept: BTreeMap<String, Hold>,
    report: Report,
    /// The report of the project on screen, and where its parts sit.
    shown: Report,
    plan: Plan,
    /// None follows the project with the worst finding.
    project: Option<String>,
    picked: Option<Pick>,
    hovered: Option<Pick>,
    /// The finding that is unfolded. None unfolds the first one.
    unfolded: Option<String>,
    sent: HashMap<String, Millis>,
    offered: Option<String>,
    size: Rc<Cell<Bounds<Pixels>>>,
    disc: Rc<Cell<Bounds<Pixels>>>,
    settling: Option<Task<()>>,
    clock: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Radar {
    fn new(state: Entity<AppState>, lab: WeakEntity<Lab>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.subscribe(&state, |this, _, signal, cx| match signal {
            Signal::Store(Change::Message { session, .. } | Change::Transcript(session) | Change::Session(session)) => {
                this.changed.insert(session.clone());
                this.settle(cx);
            }
            Signal::Store(Change::Sessions) => {
                this.changed.extend(this.state.read(cx).store.sessions.keys().cloned().collect::<Vec<_>>());
                this.settle(cx);
            }
            Signal::Connection => {
                this.asked.clear();
                this.settle(cx);
            }
            Signal::Playhead => this.settle(cx),
            _ => {}
        })];
        let changed = state.read(cx).store.sessions.keys().cloned().collect();
        let mut this = Self {
            state,
            lab,
            focus: cx.focus_handle(),
            sweep: cx.new(|_| Sweep::default()),
            traces: Vec::new(),
            changed,
            links: Links::default(),
            asked: HashSet::new(),
            kept: Options::get(cx).kept,
            report: Report::default(),
            shown: Report::default(),
            plan: Plan::default(),
            project: None,
            picked: None,
            hovered: None,
            unfolded: None,
            sent: HashMap::new(),
            offered: None,
            size: Rc::default(),
            disc: Rc::default(),
            settling: None,
            clock: None,
            _subscriptions: subscriptions,
        };
        this.settle(cx);
        this
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.settling.is_some() {
            return;
        }
        self.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.settling = None;
                this.look(cx);
            })
            .ok();
        }));
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let store = &state.store;
        for id in self.changed.drain() {
            let place = self.traces.iter().position(|trace| trace.id == id);
            let session = store.session(&id).filter(|session| session.info.time.archived.is_none());
            match (session.zip(store.transcript(&id)), place) {
                (Some((session, transcript)), Some(ix)) => self.traces[ix] = Trace::of(session, transcript),
                (Some((session, transcript)), None) => self.traces.push(Trace::of(session, transcript)),
                (None, _) => {}
            }
        }
        self.traces.retain(|trace| store.session(&trace.id).is_some_and(|known| known.info.time.archived.is_none()));
        self.traces.sort_by_key(|trace| store.sessions.get_index_of(&trace.id));
        let past = !state.is_live();
        let scope = Scope { links: &self.links, holds: &self.kept, moment: state.moment(), past };
        let report = logic::scan(&self.traces, scope);
        if report != self.report {
            self.report = report;
            self.frame();
            cx.notify();
        }
        self.read_maps(cx);
        if past {
            return self.offer(None, cx);
        }
        self.offer(Some(()), cx);
    }

    /// Cuts the report down to the project on screen.
    fn frame(&mut self) {
        let agents = &self.report.agents;
        let known = self.project.clone().filter(|project| agents.iter().any(|agent| agent.project == *project));
        let worst = self.report.findings.first().and_then(|finding| self.report.agent(&finding.who));
        let crowded = || agents.iter().max_by_key(|agent| agents.iter().filter(|a| a.project == agent.project).count());
        let project = known.or_else(|| worst.or_else(crowded).map(|agent| agent.project.clone())).unwrap_or_default();
        self.shown = self.report.only(&project);
        self.plan = logic::arrange(&self.shown);
        let gone = match &self.picked {
            Some(Pick::Agent(id)) => self.shown.agent(id).is_none(),
            Some(Pick::File(key)) => self.shown.spot(key).is_none(),
            None => false,
        };
        if gone {
            self.picked = None;
        }
    }

    /// Keeps the strongest finding that the user has not waved away above the stage.
    fn offer(&mut self, live: Option<()>, cx: &mut Context<Self>) {
        let Some(lab) = self.lab.upgrade() else { return };
        let next = live.and_then(|()| {
            let known = &lab.read(cx).dismissed;
            let mut urgent = self.report.findings.iter().filter(|finding| finding.kind.is_urgent());
            urgent.find(|finding| !known.contains(&finding.key) && !self.sent.contains_key(&finding.key)).cloned()
        });
        let key = next.as_ref().map(|finding| finding.key.clone());
        let old = std::mem::replace(&mut self.offered, key.clone()).filter(|old| Some(old) != key.as_ref());
        if old.is_none() && next.is_none() {
            return;
        }
        lab.update(cx, |lab, cx| {
            if let Some(old) = old {
                lab.withdraw(&old, cx);
            }
            if let Some(finding) = next {
                lab.offer(
                    Nudge {
                        key: finding.key,
                        feature: ID,
                        tone: tone(finding.kind),
                        text: finding.line.into(),
                        session: finding.who,
                        steer: Some(finding.steer.into()),
                    },
                    cx,
                );
            }
        });
    }

    /// Reads the code map of each folder where agents could meet.
    fn read_maps(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if let Some(seed) = state.demo.clone() {
            // The demo carries the map of one project: the one its open session belongs to.
            let root = state.store.session(&seed.active).map(|session| session.info.location.directory.clone());
            if let Some(root) = root
                && self.asked.insert(root.clone())
            {
                self.links.add(&root, &seed.files, &seed.nodes, &seed.edges);
                self.settle(cx);
            }
            return;
        }
        let Some(api) = state.api.clone().filter(|_| state.connection == Connection::Live) else { return };
        let mut busy: HashMap<&str, usize> = HashMap::new();
        for trace in self.traces.iter().filter(|trace| trace.live && !trace.root.is_empty()) {
            *busy.entry(&trace.root).or_default() += 1;
        }
        let roots: Vec<String> = busy.iter().filter(|(_, count)| **count > 1).map(|(root, _)| (*root).into()).collect();
        for root in roots {
            if !self.asked.insert(root.clone()) {
                continue;
            }
            let (api, known) = (api.clone(), self.links.clone());
            let read = cx.background_executor().spawn(async move { links(&api, root, known).await });
            cx.spawn(async move |this, cx| {
                let Some((root, found)) = read.await else { return };
                this.update(cx, |this, cx| {
                    if this.links.roots.is_empty() {
                        this.links = found;
                    } else {
                        this.links.merge(&root, found);
                    }
                    this.look(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    fn keep(&mut self, key: &str, agent: Option<Id>, cx: &mut Context<Self>) {
        match agent {
            Some(agent) => self.kept.insert(key.to_owned(), Hold { agent, since: now() }),
            None => self.kept.remove(key),
        };
        Options { kept: self.kept.clone() }.save(cx);
        self.look(cx);
        cx.notify();
    }

    fn send(&mut self, finding: &Finding, cx: &mut Context<Self>) {
        self.sent.insert(finding.key.clone(), now());
        self.state.update(cx, |state, cx| state.steer(&finding.who, finding.steer.clone(), cx));
        self.offer(Some(()), cx);
        cx.notify();
    }

    fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        self.picked = if self.picked.as_ref() == Some(&pick) { None } else { Some(pick) };
        self.unfolded = None;
        cx.notify();
    }

    fn point_at(&mut self, pick: Pick, over: bool, cx: &mut Context<Self>) {
        if over {
            self.hovered = Some(pick);
        } else if self.hovered.as_ref() == Some(&pick) {
            self.hovered = None;
        }
        cx.notify();
    }

    fn listed(&self) -> Vec<&Finding> {
        let findings = self.shown.findings.iter();
        findings.filter(|finding| self.picked.as_ref().is_none_or(|pick| pick.is_in(finding))).collect()
    }

    fn unfolded(&self) -> Option<&Finding> {
        let listed = self.listed();
        let chosen = self.unfolded.as_ref().and_then(|key| listed.iter().find(|finding| finding.key == *key));
        chosen.or(listed.first().filter(|_| self.unfolded.is_none())).copied()
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let step: isize = match event.keystroke.key.as_str() {
            "down" | "j" => 1,
            "up" | "k" => -1,
            "escape" if self.picked.is_some() => {
                self.picked = None;
                cx.stop_propagation();
                return cx.notify();
            }
            _ => return,
        };
        let listed = self.listed();
        let at = self.unfolded().and_then(|open| listed.iter().position(|finding| finding.key == open.key));
        let next = at.map_or(0, |at| at.saturating_add_signed(step).min(listed.len().saturating_sub(1)));
        self.unfolded = listed.get(next).map(|finding| finding.key.clone());
        cx.stop_propagation();
        cx.notify();
    }

    fn color(&self, agent: &str, p: Palette) -> Hsla {
        let own = [p.sky, p.leaf, p.violet, p.bark, p.lime, p.moss, p.sky_light];
        let at = self.shown.agents.iter().position(|known| *known.id == *agent);
        at.map_or(p.faint, |at| own[at % own.len()])
    }

    /// Shows ages as they grow. It stops by itself once the panel is closed, since only a paint starts it again.
    fn tick(&mut self, live: bool, cx: &mut Context<Self>) {
        if !live || self.clock.is_some() || self.shown.findings.is_empty() {
            return;
        }
        self.clock = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TICK).await;
            this.update(cx, |this, cx| {
                this.clock = None;
                this.look(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn title(&self, p: Palette, live: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let findings = self.report.findings.len();
        let agents = self.report.agents.iter().filter(|agent| agent.live).count();
        let count = |count: usize, one: &str| format!("{count} {one}{}", if count == 1 { "" } else { "s" });
        let words = if findings == 0 {
            format!("{} at work, no conflicts", count(agents, "agent"))
        } else {
            format!("{} between {}", count(findings, "finding"), count(agents, "agent"))
        };
        h_flex()
            .flex_none()
            .px_4()
            .h(px(44.))
            .gap_3()
            .border_b_1()
            .border_color(p.line)
            .child(div().flex_none().text_sm().font_semibold().child(FEATURE.name))
            .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(words))
            .when(!live, |row| {
                row.child(
                    Button::new("radar-live").small().outline().label("Back to live").on_click(
                        cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.seek(None, cx))),
                    ),
                )
            })
    }

    /// One button per project, when there is more than one.
    fn projects(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let mut projects: Vec<(&str, usize)> = Vec::new();
        for agent in &self.report.agents {
            match projects.iter_mut().find(|(id, _)| *id == agent.project) {
                Some((_, findings)) => *findings += agent.findings,
                None => projects.push((&agent.project, agent.findings)),
            }
        }
        if projects.len() < 2 {
            return None;
        }
        let on = self.shown.agents.first().map(|agent| agent.project.clone()).unwrap_or_default();
        let store = &self.state.read(cx).store;
        let chips: Vec<_> = projects
            .into_iter()
            .map(|(id, findings)| {
                let known = store.projects.iter().find(|project| project.id == id).map(|project| project.label());
                let root = || self.traces.iter().find(|trace| trace.project == id).map(|trace| trace.root.as_str());
                let folder = |root: &str| root.rsplit(['/', '\\']).next().unwrap_or(root).to_owned();
                let label = known.map(str::to_owned).or_else(|| root().map(folder)).unwrap_or_else(|| "Folder".into());
                (id.to_owned(), label, findings)
            })
            .collect();
        Some(h_flex().flex_none().flex_wrap().gap_1().px_4().pt_3().children(chips.into_iter().map(
            |(id, label, findings)| {
                let text = if findings == 0 { label } else { format!("{label}  {findings}") };
                Button::new(SharedString::from(format!("radar-project-{id}")))
                    .small()
                    .ghost()
                    .selected(id == on)
                    .label(text)
                    .when(id != on, |button| button.text_color(p.muted))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.project = Some(id.clone());
                        this.picked = None;
                        this.unfolded = None;
                        this.frame();
                        cx.notify();
                    }))
            },
        )))
    }

    fn disc(&self, p: Palette, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let bounds = self.disc.get();
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let narrow = w < 440.0;
        let side = if narrow { 70.0 } else { 124.0 };
        let radius = (w * 0.5 - side).min(h * 0.5 - 34.0).max(40.0);
        let place = move |at: (f32, f32)| (w * 0.5 + at.0 * radius, h * 0.5 + at.1 * radius);
        let known = self.disc.clone();
        let this = cx.entity();
        let measure = canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let pane = div().relative().size_full().overflow_hidden().child(measure);
        if w < 1.0 {
            return pane.into_any_element();
        }
        let ring = |share: f32, color: Hsla| {
            let r = radius * share;
            let at = place((0.0, 0.0));
            div()
                .absolute()
                .left(px(at.0 - r))
                .top(px(at.1 - r))
                .size(px(r * 2.0))
                .rounded_full()
                .border_1()
                .border_color(color)
        };
        let moving = live && Settings::get(cx).effects.motion && self.shown.agents.iter().any(|agent| agent.live);
        self.sweep.update(cx, |sweep, _| (sweep.on, sweep.radius) = (moving, radius));

        let pointed = self.hovered.as_ref().or(self.picked.as_ref());
        let lit_agent = |id: &Id| self.lit(pointed, Some(id), None);
        let lit_spot = |key: &Key| self.lit(pointed, None, Some(key));
        let beams: Vec<_> = self
            .shown
            .beams
            .iter()
            .map(|beam| {
                let (agent, spot) = (&self.shown.agents[beam.agent], &self.shown.spots[beam.spot]);
                let own = if beam.stale { p.coral } else { self.color(&agent.id, p) };
                let on = match pointed {
                    Some(Pick::Agent(id)) => *id == agent.id,
                    Some(Pick::File(key)) => *key == spot.key,
                    None => true,
                };
                let calm = if spot.heat < 0.2 && pointed.is_none() { 0.55 } else { 0.0 };
                let color = mix(own, p.bg, if on { calm } else { 0.82 });
                let width = if beam.live {
                    3.0
                } else if beam.edited {
                    2.0
                } else {
                    1.5
                };
                (place(self.plan.agents[beam.agent]), place(self.plan.spots[beam.spot]), !beam.edited, width, color)
            })
            .collect();
        let lines = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let mut shapes = Shapes::new(bounds.origin, p);
                for (from, to, dashed, width, color) in &beams {
                    let (from, to) = (v2(from.0, from.1), v2(to.0, to.1));
                    if !dashed {
                        shapes.line(from, to, *width, *color);
                        continue;
                    }
                    let length = (to - from).length();
                    let mut at = 0.0;
                    while at < length {
                        let end = (at + 6.0).min(length);
                        shapes.line(from.lerp(to, at / length), from.lerp(to, end / length), *width, *color);
                        at += 11.0;
                    }
                }
                shapes.paint(window);
            },
        )
        .absolute()
        .size_full();

        let agents: Vec<_> = self
            .shown
            .agents
            .iter()
            .zip(&self.plan.agents)
            .map(|(agent, at)| {
                let (x, y) = place(*at);
                let own = if lit_agent(&agent.id) { self.color(&agent.id, p) } else { mix(p.faint, p.bg, 0.6) };
                let worst = self.shown.findings.iter().find(|finding| finding.who == agent.id);
                let picked = self.picked == Some(Pick::Agent(agent.id.clone()));
                let halo = worst.map_or(p.bg, |finding| tone(finding.kind).color(p));
                let dot = div()
                    .size(px(20.))
                    .flex_none()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(p.bg)
                    .border_2()
                    .border_color(if picked { p.text } else { halo })
                    .child(
                        div()
                            .size(px(10.))
                            .rounded_full()
                            .when(agent.live, |dot| dot.bg(own))
                            .when(!agent.live, |dot| dot.border_2().border_color(own)),
                    );
                let label = div()
                    .text_xs()
                    .truncate()
                    .when(!lit_agent(&agent.id), |label| label.text_color(p.faint))
                    .child(agent.name.clone());
                let blip = self.blip(format!("radar-agent-{}", agent.id), Pick::Agent(agent.id.clone()), cx);
                let blip = blip.aria_label(agent.name.clone());
                let beside = at.0.abs() > 0.3;
                let room = side - 18.0;
                if beside && at.0 > 0.0 {
                    return blip
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .left(px(x - 10.))
                        .top(px(y - 10.))
                        .max_w(px(room + 20.))
                        .child(dot)
                        .child(label);
                }
                if beside {
                    return blip
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .right(px(w - x - 10.))
                        .top(px(y - 10.))
                        .max_w(px(room + 20.))
                        .child(label)
                        .child(dot);
                }
                let blip = blip.flex().flex_col().items_center().left(px(x - 80.)).w(px(160.));
                if at.1 < 0.0 {
                    return blip.top(px(y - 28.)).child(label).child(dot);
                }
                blip.top(px(y - 10.)).child(dot).child(label)
            })
            .collect();
        let spots: Vec<_> = self
            .shown
            .spots
            .iter()
            .zip(&self.plan.spots)
            .map(|(spot, at)| {
                let (x, y) = place(*at);
                let on = lit_spot(&spot.key);
                let color = if on { heat(spot.heat, p) } else { mix(p.faint, p.bg, 0.6) };
                let picked = self.picked == Some(Pick::File(spot.key.clone()));
                let size = 9.0 + spot.heat * 5.0;
                let quiet = spot.heat < 0.2 && !picked && !(on && pointed.is_some());
                let name = file_name(&spot.path).to_owned();
                self.blip(format!("radar-file-{}", spot.key), Pick::File(spot.key.clone()), cx)
                    .aria_label(spot.path.clone())
                    .flex()
                    .flex_col()
                    .items_center()
                    .left(px(x - 70.))
                    .top(px(y - size * 0.5 - 2.0))
                    .w(px(140.))
                    .child(
                        div()
                            .size(px(size + 4.0))
                            .flex_none()
                            .rounded(px(4.))
                            .border_2()
                            .border_color(if picked { p.text } else { p.bg })
                            .bg(color),
                    )
                    .when(!(quiet && narrow), |blip| {
                        blip.child(
                            h_flex()
                                .max_w_full()
                                .gap_1()
                                .px_1()
                                .rounded(px(4.))
                                .bg(p.bg.opacity(0.86))
                                .text_xs()
                                .text_color(if quiet || !on { p.faint } else { p.text })
                                .when(spot.held_by.is_some(), |label| label.child(super::radar::lock(p.lime)))
                                .child(div().min_w_0().truncate().child(name)),
                        )
                    })
            })
            .collect();
        pane.child(ring(1.0, p.line_strong))
            .child(ring(0.7, p.line))
            .child(ring(0.38, p.line))
            .child(self.sweep.clone())
            .child(lines)
            .children(spots)
            .children(agents)
            .into_any_element()
    }

    /// Whether something stays bright while the pointer is on `pointed`.
    fn lit(&self, pointed: Option<&Pick>, agent: Option<&Id>, file: Option<&Key>) -> bool {
        let joined = |agent: &Id, file: &Key| {
            self.shown
                .beams
                .iter()
                .any(|beam| self.shown.agents[beam.agent].id == *agent && self.shown.spots[beam.spot].key == *file)
        };
        match (pointed, agent, file) {
            (None, ..) => true,
            (Some(Pick::Agent(on)), Some(agent), _) => on == agent,
            (Some(Pick::Agent(on)), _, Some(file)) => joined(on, file),
            (Some(Pick::File(on)), _, Some(file)) => on == file,
            (Some(Pick::File(on)), Some(agent), _) => joined(agent, on),
            _ => true,
        }
    }

    fn blip(&self, id: String, pick: Pick, cx: &mut Context<Self>) -> gpui_kit::Stateful<Div> {
        let (over, press, key) = (pick.clone(), pick.clone(), pick);
        div()
            .id(ElementId::from(SharedString::from(id)))
            .absolute()
            .cursor_pointer()
            .tab_index(0)
            .on_hover(cx.listener(move |this, on: &bool, _, cx| this.point_at(over.clone(), *on, cx)))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(press.clone(), cx)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.pick(key.clone(), cx);
                }
            }))
            .focus_visible(|blip| blip.bg(Palette::of_focus()))
    }

    fn legend(&self, p: Palette) -> impl IntoElement {
        let dash =
            |color: Hsla| h_flex().gap(px(3.)).children((0..3).map(move |_| div().w(px(5.)).h(px(2.)).bg(color)));
        let entry = |mark: AnyElement, text: &'static str| {
            h_flex().gap_1p5().child(mark).child(div().text_xs().text_color(p.muted).child(text))
        };
        h_flex()
            .flex_none()
            .flex_wrap()
            .justify_center()
            .gap_x_4()
            .gap_y_1()
            .px_4()
            .pb_3()
            .child(entry(div().w(px(21.)).h(px(2.)).bg(p.muted).into_any_element(), "Edited"))
            .child(entry(dash(p.muted).into_any_element(), "Read"))
            .child(entry(dash(p.coral).into_any_element(), "Read, old copy"))
            .child(entry(div().size(px(9.)).rounded(px(2.)).bg(p.coral).into_any_element(), "Contested file"))
    }

    /// What the user picked on the radar, with what can be done about it.
    fn card(&self, p: Palette, live: bool, moment: Millis, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = v_flex().gap_2().p_3().rounded(px(8.)).border_1().border_color(p.line_strong).bg(p.raised);
        let clear =
            Button::new("radar-clear").small().ghost().label("Show all").on_click(cx.listener(|this, _, _, cx| {
                this.picked = None;
                cx.notify();
            }));
        match self.picked.as_ref()? {
            Pick::Agent(id) => {
                let agent = self.shown.agent(id)?;
                let open = id.clone();
                Some(
                    card.child(
                        h_flex()
                            .gap_2()
                            .child(div().size(px(10.)).flex_none().rounded_full().bg(self.color(id, p)))
                            .child(
                                div().flex_1().min_w_0().truncate().text_sm().font_semibold().child(agent.name.clone()),
                            )
                            .child(clear)
                            .child(Button::new("radar-open").small().label("Open").on_click(cx.listener(
                                move |this, _, _, cx| this.state.update(cx, |state, cx| state.open(open.clone(), cx)),
                            ))),
                    )
                    .into_any_element(),
                )
            }
            Pick::File(key) => {
                let spot = self.shown.spot(key)?.clone();
                let hold = self.kept.get(&**key).cloned();
                let keeper = hold.as_ref().map(|hold| (self.name(&hold.agent, cx), hold.since));
                let release = key.clone();
                let choices: Vec<_> = self
                    .shown
                    .agents
                    .iter()
                    .filter(|agent| agent.live)
                    .map(|agent| {
                        let (key, id) = (key.clone(), agent.id.clone());
                        Button::new(SharedString::from(format!("radar-keep-{}", agent.id)))
                            .small()
                            .outline()
                            .max_w_full()
                            .label(agent.name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.keep(&key, Some(id.clone()), cx)))
                    })
                    .collect();
                Some(
                    card.child(
                        h_flex()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_0().truncate().text_sm().font_semibold().child(spot.path.clone()),
                            )
                            .child(clear),
                    )
                    .when(live, |card| match keeper {
                        Some((name, since)) => card.child(
                            h_flex()
                                .gap_2()
                                .child(lock(p.lime))
                                .child(div().flex_1().min_w_0().text_sm().text_color(p.muted).child(format!(
                                    "Kept for {name} since {}. You hear about it when another agent opens it.",
                                    ago(moment - since)
                                )))
                                .child(
                                    Button::new("radar-release")
                                        .small()
                                        .label("Release")
                                        .on_click(cx.listener(move |this, _, _, cx| this.keep(&release, None, cx))),
                                ),
                        ),
                        None => card
                            .child(div().text_xs().text_color(p.muted).child("Keep this file for one agent"))
                            .child(h_flex().flex_wrap().gap_1p5().children(choices)),
                    })
                    .into_any_element(),
                )
            }
        }
    }

    fn name(&self, id: &Id, cx: &App) -> String {
        let session = self.state.read(cx).store.session(id);
        session.and_then(|session| session.info.title.clone()).unwrap_or_else(|| "an agent".into())
    }

    fn row(
        &self,
        ix: usize,
        finding: &Finding,
        open: bool,
        live: bool,
        moment: Millis,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, press, file) = (finding.key.clone(), finding.key.clone(), Pick::File(finding.file.clone()));
        let mark = tone(finding.kind).color(p);
        let sent = self.sent.get(&finding.key).copied();
        let toggle = move |this: &mut Self, key: &str, cx: &mut Context<Self>| {
            this.unfolded = Some(if open { String::new() } else { key.to_owned() });
            cx.notify();
        };
        let head = h_flex()
            .id(SharedString::from(format!("radar-finding-{ix}")))
            .aria_label(finding.title.clone())
            .tab_index(0)
            .items_start()
            .gap_2p5()
            .p_3()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|head| head.bg(p.lifted))
            .focus_visible(|head| head.bg(p.lifted))
            .on_click(cx.listener(move |this, _, _, cx| toggle(this, &press, cx)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    toggle(this, &key, cx);
                }
            }))
            .child(div().mt(px(6.)).size(px(8.)).flex_none().rounded_full().bg(mark))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().when(open, |title| title.font_semibold()).child(finding.title.clone()))
                    .when(!open, |body| {
                        let last = finding.facts.last().map(|fact| format!("{}, {}", fact.text, ago(moment - fact.at)));
                        body.child(div().text_xs().text_color(p.muted).truncate().child(last.unwrap_or_default()))
                    }),
            )
            .when(sent.is_some() && !open, |head| {
                head.child(div().flex_none().text_xs().text_color(p.leaf).child("Sent"))
            });
        let card = v_flex()
            .id(SharedString::from(format!("radar-card-{ix}")))
            .rounded(px(8.))
            .border_1()
            .border_color(if open { p.line_strong } else { p.line })
            .when(open, |card| card.bg(p.raised))
            .on_hover(cx.listener(move |this, on: &bool, _, cx| this.point_at(file.clone(), *on, cx)))
            .child(head);
        if !open {
            return card.into_any_element();
        }
        let facts = finding.facts.iter().map(|fact| self.fact(fact, moment, p));
        card.child(
            v_flex()
                .gap_3()
                .pl(px(30.))
                .pr_3()
                .pb_3()
                .child(v_flex().gap_1().children(facts))
                .when(live, |body| body.child(self.advice(finding, sent, moment, p, cx))),
        )
        .into_any_element()
    }

    fn fact(&self, fact: &Fact, moment: Millis, p: Palette) -> Div {
        h_flex()
            .items_start()
            .gap_2()
            .text_sm()
            .child(div().mt(px(7.)).size(px(6.)).flex_none().rounded_full().bg(self.color(&fact.agent, p)))
            .child(div().flex_1().min_w_0().text_color(p.muted).child(fact.text.clone()))
            .child(div().flex_none().text_xs().mt(px(2.)).text_color(p.faint).child(ago(moment - fact.at)))
    }

    /// The suggested message. It goes out only when the user presses the button.
    fn advice(
        &self,
        finding: &Finding,
        sent: Option<Millis>,
        moment: Millis,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = self.name(&finding.who, cx);
        let (send, edit, look) = (finding.clone(), finding.clone(), finding.who.clone());
        let button = if sent.is_some() {
            Button::new("radar-send").label("Send again")
        } else {
            Button::new("radar-send").primary().label("Send to agent")
        };
        v_flex()
            .gap_2()
            .child(div().text_xs().text_color(p.faint).child(match sent {
                Some(at) => format!("Sent to {name}, {}", ago(moment - at)),
                None => format!("Suggested message to {name}"),
            }))
            .child(
                div()
                    .px_2p5()
                    .py_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.bg)
                    .text_sm()
                    .child(finding.steer.clone()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(button.small().on_click(cx.listener(move |this, _, _, cx| this.send(&send, cx))))
                    .child(Button::new("radar-edit").small().ghost().label("Edit first").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.state.update(cx, |state, cx| {
                                state.open(edit.who.clone(), cx);
                                cx.emit(Signal::Ask(edit.steer.clone().into()));
                            });
                        },
                    )))
                    .child(Button::new("radar-look").small().ghost().label("Look").on_click(cx.listener(
                        move |this, _, _, cx| this.state.update(cx, |state, cx| state.open(look.clone(), cx)),
                    ))),
            )
    }

    fn findings(&self, live: bool, moment: Millis, p: Palette, cx: &mut Context<Self>) -> Div {
        let open = self.unfolded().map(|finding| finding.key.clone());
        let listed: Vec<Finding> = self.listed().into_iter().cloned().collect();
        let none = listed.is_empty();
        let rows: Vec<_> = listed
            .iter()
            .enumerate()
            .map(|(ix, finding)| self.row(ix, finding, open.as_ref() == Some(&finding.key), live, moment, p, cx))
            .collect();
        let calm = match &self.picked {
            Some(Pick::Agent(_)) => "This agent has no conflicts.",
            Some(Pick::File(_)) => "No conflict around this file.",
            None => "No conflicts here. Agents that read, edit or depend on the same files show up in this list.",
        };
        v_flex()
            .gap_2()
            .p_4()
            .children(self.card(p, live, moment, cx))
            .children(rows)
            .when(none, |list| list.child(div().py_2().text_sm().text_color(p.muted).child(calm)))
            .children(self.kept_files(live, p, cx))
            .child(div().pt_2().text_xs().text_color(p.faint).child(self.limits()))
    }

    /// Files the user keeps for an agent, also when nobody is near them.
    fn kept_files(&self, live: bool, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let rows: Vec<_> = self
            .kept
            .iter()
            .filter(|(_, hold)| self.shown.agent(&hold.agent).is_some())
            .map(|(key, hold)| (key.clone(), file_name(key).to_owned(), self.name(&hold.agent, cx)))
            .collect();
        if rows.is_empty() || !live {
            return None;
        }
        Some(v_flex().pt_2().gap_1().child(div().text_xs().text_color(p.faint).child("Kept files")).children(
            rows.into_iter().map(|(key, file, name)| {
                h_flex()
                    .gap_2()
                    .child(lock(p.lime))
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(format!("{file} for {name}")))
                    .child(
                        Button::new(SharedString::from(format!("radar-free-{key}")))
                            .small()
                            .ghost()
                            .label("Release")
                            .on_click(cx.listener(move |this, _, _, cx| this.keep(&key, None, cx))),
                    )
            }),
        ))
    }

    fn limits(&self) -> String {
        let project = self.shown.agents.first().map(|agent| agent.project.as_str()).unwrap_or_default();
        let mapped = self.traces.iter().any(|trace| trace.project == project && self.links.covers(&trace.root));
        let seen = "The radar sees read, search and edit calls. It does not see files that a shell command changes.";
        if mapped {
            return seen.into();
        }
        format!("{seen} This folder has no code map, so files that depend on each other are not compared.")
    }

    fn empty(&self, p: Palette) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_6()
            .child(gpui_kit::component::Icon::empty().path("icons/radar.svg").size(px(28.)).text_color(p.faint))
            .child(div().text_sm().font_semibold().child("No agents are working"))
            .child(div().max_w(px(380.)).text_sm().text_center().text_color(p.muted).child(
                "When two or more work in one folder, this shows who reads and edits the same files, and warns before one overwrites the other.",
            ))
            .into_any_element()
    }
}

impl Render for Radar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = self.state.read(cx);
        let (live, moment) = (state.is_live(), state.moment());
        self.tick(live, cx);
        let size = self.size.get().size;
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        let (known, this) = (self.size.clone(), cx.entity());
        let measure = canvas(
            move |bounds, window, _| {
                if known.replace(bounds) != bounds {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let root = v_flex()
            .id("conflict-radar")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(Palette::sheer(p.bg, cx))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .child(measure)
            .child(self.title(p, live, cx));
        if self.report.agents.is_empty() {
            return root.child(self.empty(p));
        }
        let projects = self.projects(p, cx);
        let disc = self.disc(p, live, cx);
        let findings = self.findings(live, moment, p, cx);
        let radar = v_flex().min_h_0().child(div().flex_1().min_h_0().child(disc)).child(self.legend(p));
        if w >= WIDE {
            return root.children(projects).child(
                h_flex().flex_1().min_h_0().items_stretch().child(radar.flex_1().min_w_0()).child(
                    div()
                        .id("radar-findings")
                        .w(px(400.))
                        .flex_none()
                        .overflow_y_scroll()
                        .border_l_1()
                        .border_color(p.line)
                        .child(findings),
                ),
            );
        }
        root.child(
            v_flex()
                .id("radar-stack")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(projects)
                .child(radar.flex_none().h(px((h * 0.5).clamp(250.0, 460.0))))
                .child(findings.border_t_1().border_color(p.line)),
        )
    }
}

/// The turning beam. It has its own entity, so its frames do not repaint the list.
#[derive(Default)]
struct Sweep {
    on: bool,
    radius: f32,
    next: Option<Task<()>>,
}

impl Render for Sweep {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        if self.on && self.next.is_none() {
            self.next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FRAME).await;
                this.update(cx, |this: &mut Self, cx| {
                    this.next = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        let (on, radius) = (self.on, self.radius);
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                if !on {
                    return;
                }
                let lead = (now() % TURN / TURN) as f32 * TAU;
                let centre = bounds.center();
                let at = |angle: f32| point(centre.x + px(angle.cos() * radius), centre.y + px(angle.sin() * radius));
                let mut wedge = PathBuilder::fill();
                wedge.move_to(centre);
                (0..=16).for_each(|step| wedge.line_to(at(lead - step as f32 * 0.045)));
                wedge.close();
                if let Ok(path) = wedge.build() {
                    window.paint_path(path, p.lime.opacity(0.09));
                }
            },
        )
        .absolute()
        .size_full()
    }
}

/// Reads the code map of one folder. Nothing when it was never built.
async fn links(api: &Api, root: String, mut known: Links) -> Option<(String, Links)> {
    let files = api.graph_files(&root).await.ok().filter(|files| !files.is_empty())?;
    let nodes = api.graph_nodes(&root, usize::MAX).await.ok()?;
    let edges = api.graph_edges(&root, usize::MAX).await.ok()?;
    known.add(&root, &files, &nodes, &edges);
    Some((root, known))
}

fn heat(heat: f32, p: Palette) -> Hsla {
    match heat {
        ..0.2 => p.faint,
        0.2..0.5 => p.lime,
        0.5..0.85 => p.amber,
        _ => p.coral,
    }
}

fn lock(color: Hsla) -> impl IntoElement {
    gpui_kit::component::Icon::empty().path("icons/lock.svg").size(px(12.)).flex_none().text_color(color)
}

fn ago(ms: f64) -> String {
    if ms < 1_500.0 { "just now".into() } else { format!("{} ago", duration(ms)) }
}
