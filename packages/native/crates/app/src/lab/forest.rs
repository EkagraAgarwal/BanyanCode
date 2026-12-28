//! Every session of the project as its own small tree on one piece of land.

use std::rc::Rc;

use banyan_client::api::SessionQuery;
use banyan_client::lab::forest::{self as data, MOST, Measure, Mood, More, Plant, Season, Span};
use banyan_client::{Change, Millis};
use banyan_scene::anim::Follow;
use banyan_scene::lab::forest::{Face, Form, LAND, Land, Seedling, hit, seed};
use banyan_scene::math::{V2, lerp, v2, v3};
use banyan_scene::tree::Role;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent, Subscription,
    Task, Window, div, px,
};

use super::eye::Eye;
use super::parts::{card, fact, legend, message};
use super::{Kit, LabView};
use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

pub const VIEW: LabView = LabView {
    id: "forest",
    name: "Forest",
    about: "Every session of this project as its own tree, in rows by week or month. See at a glance where the work \
            and the money went, and what failed.",
    icon: "icons/trees.svg",
    open: |kit, window, cx| cx.new(|cx| Forest::new(kit, window, cx)).into(),
};

const YAW: f32 = 0.3;
const PITCH: f32 = 0.62;
const PANEL: f32 = 236.0;
const LABEL: f32 = 78.0;
const TIP: (f32, f32) = (268.0, 196.0);
/// Days without a change after which a tree is as faded as it gets.
const FADED: f64 = 90.0;

struct Forest {
    state: Entity<AppState>,
    eye: Eye,
    /// What the service knows beyond the session list: archived sessions and subagents.
    more: More,
    directory: String,
    plants: Vec<Plant>,
    /// Older sessions than the ones shown exist.
    cut: bool,
    span: Span,
    seasons: Vec<Season>,
    /// Which plant stands on each spot of the land.
    order: Vec<usize>,
    land: Land,
    measure: Measure,
    /// Sizes before the last change of measure, and how far the trees are from them.
    was: Vec<f32>,
    turn: Follow,
    stale: bool,
    fit: bool,
    fresh: bool,
    faces: Rc<Vec<Face>>,
    hover: Option<(usize, V2)>,
    _fetch: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Forest {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&kit.state, |this, _, signal, cx| {
                match signal {
                    Signal::Store(Change::Sessions | Change::Session(_) | Change::Permissions | Change::Forms) => {}
                    Signal::Active | Signal::Playhead => {}
                    Signal::Connection => this.fetch(cx),
                    _ => return,
                }
                this.stale = true;
                cx.notify();
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            state: kit.state,
            eye: Eye::new(YAW, PITCH),
            more: More::new(),
            directory: String::new(),
            plants: Vec::new(),
            cut: false,
            span: Span::Week,
            seasons: Vec::new(),
            order: Vec::new(),
            land: Land::default(),
            measure: Measure::Tokens,
            was: Vec::new(),
            turn: Follow::at(1.0),
            stale: true,
            fit: true,
            fresh: true,
            faces: Rc::default(),
            hover: None,
            _fetch: None,
            _subscriptions: subscriptions,
        };
        this.eye.zoom = (1.2, 60.0);
        this.fetch(cx);
        this
    }

    /// Asks for the sessions the app does not keep. Without them the forest still shows what it has.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        self.directory = state.directory.clone();
        let Some(api) = state.api.clone() else { return };
        let ask = |archived| {
            let directory = Some(self.directory.clone());
            api.sessions(SessionQuery { directory, archived, limit: 5 * MOST as u32, ..Default::default() })
        };
        let (open, archived) = (ask(false), ask(true));
        self._fetch = Some(cx.spawn(async move |this, cx| {
            let pages = [open.await, archived.await];
            let more = pages.into_iter().flatten().flat_map(|page| page.items).map(|info| (info.id.clone(), info));
            let more: More = more.collect();
            this.update(cx, |forest, cx| {
                (forest.more, forest.stale) = (more, true);
                cx.notify();
            })
            .ok();
        }));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        if self.state.read(cx).directory != self.directory {
            self.more.clear();
            self.fetch(cx);
        }
        let state = self.state.read(cx);
        let now = now();
        let mut plants = data::plants(&state.store, &self.more, &state.directory, state.playhead, now);
        if state.demo.is_some() && !plants.is_empty() {
            plants.extend(data::demo(now).into_iter().filter(|plant| plant.created <= state.moment()));
            plants.sort_by(|a, b| b.created.total_cmp(&a.created));
        }
        self.cut = plants.len() > MOST;
        plants.truncate(MOST);
        (self.span, self.seasons) = data::seasons(&plants, now);
        self.order = self.seasons.iter().flat_map(|season| season.plants.iter().copied()).collect();
        let land = Land::new(&self.seasons.iter().map(|season| season.plants.len()).collect::<Vec<_>>());
        self.fit |= land != self.land;
        (self.land, self.plants, self.hover) = (land, plants, None);
        self.was.clear();
    }

    /// Area grows with the work, so twice the tokens does not look like eight times as much.
    fn sizes(&self) -> Vec<f32> {
        let most = self.plants.iter().map(|plant| plant.measure(self.measure)).fold(0.0, f64::max).max(1e-9);
        self.plants.iter().map(|plant| (plant.measure(self.measure) / most).sqrt() as f32).collect()
    }

    fn seedlings(&self, now: Millis) -> Vec<Seedling> {
        let sizes = self.sizes();
        let seedling = |&ix: &usize| {
            let plant = &self.plants[ix];
            let was = self.was.get(ix).copied().unwrap_or(sizes[ix]);
            let idle = ((now - plant.updated) / 86_400_000.0 / FADED).clamp(0.0, 1.0) as f32;
            Seedling {
                seed: seed(&plant.id),
                size: lerp(was, sizes[ix], self.turn.value),
                form: match plant.mood {
                    Mood::Working => Form::Crown(Role::Sap),
                    Mood::Waiting => Form::Crown(Role::Attention),
                    Mood::Done => Form::Crown(Role::Foliage),
                    Mood::Failed => Form::Bare,
                    Mood::Interrupted => Form::Cut,
                    Mood::Archived => Form::Stump,
                },
                roots: plant.agents,
                haze: idle.powf(0.8) * 0.5,
            }
        };
        self.order.iter().map(seedling).collect()
    }

    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dt = self.eye.tick();
        if self.stale {
            self.refresh(cx);
        }
        let effects = Settings::get(cx).effects;
        if !effects.three_d {
            self.eye.camera.yaw.target = YAW;
            self.eye.camera.pitch.target = PITCH;
        }
        if !self.eye.placed() || self.plants.is_empty() {
            return;
        }
        if self.fit || self.fresh {
            self.frame();
        }
        let still = self.fresh || !effects.motion;
        let moving = self.eye.camera.step(if still { 10.0 } else { dt });
        let growing = self.turn.step(if still { 10.0 } else { dt }, 7.0);
        (self.fit, self.fresh) = (false, false);
        self.faces = Rc::new(self.land.draw(&self.seedlings(now()), &self.eye.camera));
        if moving || growing {
            window.request_animation_frame();
        }
    }

    /// Fits the whole land, with room at its left end for the dates.
    fn frame(&mut self) {
        let corners = self.land.corners();
        self.eye.camera.fit(corners, 26.0);
        let room = LABEL / self.eye.camera.zoom.target.max(0.1);
        self.eye.camera.fit(corners.into_iter().map(|at| v3(if at.x < 1.0 { -room } else { at.x }, at.y, at.z)), 26.0);
    }

    fn at(&self, at: V2) -> Option<usize> {
        let ground = self.eye.camera.ground(at);
        let tree = hit(&self.faces, at).map(|tree| tree as usize).or_else(|| self.land.spot_at(v2(ground.x, ground.z)));
        tree.filter(|spot| *spot < self.order.len())
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.eye.moved(event, Settings::get(cx).effects.three_d) {
            self.hover = None;
            return cx.notify();
        }
        if self.eye.dragging() {
            return;
        }
        let at = self.eye.local(event.position);
        let hover = self.at(at).map(|spot| (spot, at));
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.eye.up(event) else { return };
        if let Some(spot) = self.at(at) {
            self.open(self.order[spot], cx);
        }
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(plant) = self.plants.get(ix) else { return };
        let (id, sample) = (plant.id.clone(), plant.sample);
        let info = self.more.get(&id).cloned();
        self.state.update(cx, |state, cx| {
            if sample {
                return state.notice("This tree is a sample. It only exists to fill the demo.", cx);
            }
            // Archived sessions are not in the list the app keeps.
            if let Some(info) = info.filter(|_| state.store.session(&id).is_none()) {
                state.store.put_session(info);
            }
            state.open(id, cx);
        });
    }

    fn resize(&mut self, measure: Measure, cx: &mut Context<Self>) {
        if self.measure == measure {
            return;
        }
        self.was = self.sizes();
        self.measure = measure;
        self.turn = Follow::at(0.0);
        self.turn.target = 1.0;
        cx.notify();
    }

    /// The date of every row that has room for it, beside its left end.
    fn labels(&self, p: Palette) -> Vec<AnyElement> {
        let camera = &self.eye.camera;
        let mut taken: Vec<f32> = Vec::new();
        let rows = self.seasons.iter().zip(&self.land.rows);
        rows.filter_map(|(season, (near, far))| {
            let middle = (near + far) * 0.5;
            let ends = [0.0, self.land.width].map(|x| camera.project(v3(x, 0.0, middle)));
            let at = if ends[0].x <= ends[1].x { ends[0] } else { ends[1] };
            if taken.iter().any(|y| (y - at.y).abs() < 15.0) {
                return None;
            }
            taken.push(at.y);
            let label = div()
                .absolute()
                .left(px(at.x - LABEL - 14.0))
                .top(px(at.y - 8.0))
                .w(px(LABEL))
                .text_right()
                .text_xs()
                .line_height(px(16.))
                .whitespace_nowrap()
                .text_color(p.muted)
                .child(season.label.clone());
            Some(label.into_any_element())
        })
        .collect()
    }

    fn tip(&self, p: Palette, spot: usize, at: V2) -> impl IntoElement + use<> {
        let plant = &self.plants[self.order[spot]];
        let view = self.eye.size();
        let left = if at.x + 18.0 + TIP.0 < view.x { at.x + 18.0 } else { (at.x - 18.0 - TIP.0).max(4.0) };
        let top = (at.y + 14.0).min(view.y - TIP.1).max(4.0);
        let age = now() - plant.updated;
        let changed = if age < 60_000.0 { "just now".to_owned() } else { format!("{} ago", span_of(age)) };
        let outcome = match (plant.mood, plant.failed) {
            (Mood::Working, _) => "Working now",
            (Mood::Waiting, _) => "Needs your answer",
            (Mood::Done, _) => "Done",
            (Mood::Failed, _) => "Failed",
            (Mood::Interrupted, _) => "Interrupted",
            (Mood::Archived, true) => "Archived, had failed",
            (Mood::Archived, false) => "Archived",
        };
        let model = if plant.model.is_empty() { "Not known".to_owned() } else { plant.model.clone() };
        card(p)
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(TIP.0))
            .gap_1()
            .text_xs()
            .child(div().text_sm().font_medium().line_clamp(2).child(plant.title.clone()))
            .child(fact(p, "State", outcome))
            .child(fact(p, "Model", model))
            .child(fact(p, "Cost", money(plant.cost)))
            .child(fact(p, "Tokens", compact(plant.tokens)))
            .child(fact(p, "From start to last change", span_of(plant.measure(Measure::Time))))
            .when(plant.agents > 0, |tip| tip.child(fact(p, "Subagents", plant.agents.to_string())))
            .child(fact(p, "Last change", changed))
            .when(plant.sample, |tip| tip.child(div().text_color(p.faint).child("Sample tree for the demo")))
    }

    fn panel(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = |mood: Mood| self.plants.iter().filter(|plant| plant.mood == mood).count();
        let all = self.plants.len();
        let failed = self.plants.iter().filter(|plant| plant.failed).count();
        let agents: usize = self.plants.iter().map(|plant| plant.agents).sum();
        let total = |by: Measure| self.plants.iter().map(|plant| plant.measure(by)).sum::<f64>();
        let biggest = (0..all)
            .max_by(|a, b| self.plants[*a].measure(self.measure).total_cmp(&self.plants[*b].measure(self.measure)));
        let size = |measure: Measure, name: &'static str, tip: &'static str| {
            Button::new(name)
                .ghost()
                .xsmall()
                .label(name)
                .tooltip(tip)
                .selected(self.measure == measure)
                .on_click(cx.listener(move |this, _, _, cx| this.resize(measure, cx)))
        };
        let heading = |text: &'static str| div().pt_1().text_xs().text_color(p.faint).child(text);
        let state = self.state.read(cx);
        let rows = match self.span {
            Span::Week => "Each row is a week, named by its Monday. The newest is in front.",
            Span::Month => "Each row is a month. The newest is in front.",
        };
        v_flex().id("forest-panel").flex_none().w(px(PANEL)).h_full().border_l_1().border_color(p.line).child(
            div().flex_1().min_h_0().overflow_y_scrollbar().child(
                v_flex()
                    .p_3()
                    .gap_1p5()
                    .text_sm()
                    .child(fact(p, "Sessions", all.to_string()))
                    .when(agents > 0, |panel| panel.child(fact(p, "Subagents", agents.to_string())))
                    .child(fact(p, "Spent", money(total(Measure::Cost))))
                    .child(fact(p, "Tokens", compact(total(Measure::Tokens))))
                    .child(fact(
                        p,
                        "Failed",
                        format!("{failed} of {all}, {:.0}%", failed as f32 / all.max(1) as f32 * 100.0),
                    ))
                    .when(count(Mood::Working) > 0, |panel| {
                        panel.child(fact(p, "Working now", count(Mood::Working).to_string()))
                    })
                    .when(count(Mood::Waiting) > 0, |panel| {
                        panel.child(fact(p, "Need your answer", count(Mood::Waiting).to_string()))
                    })
                    .child(heading("Biggest tree"))
                    .children(biggest.map(|ix| {
                        div()
                            .id("forest-biggest")
                            .cursor_pointer()
                            .rounded(px(6.))
                            .hover(|row| row.bg(p.lifted))
                            .line_clamp(2)
                            .child(self.plants[ix].title.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.open(ix, cx)))
                    }))
                    .child(heading("Size shows"))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(size(Measure::Tokens, "Tokens", "Bigger trees used more tokens"))
                            .child(size(Measure::Cost, "Cost", "Bigger trees cost more"))
                            .child(size(Measure::Time, "Time", "Bigger trees took longer from start to last change")),
                    )
                    .child(heading("What the trees mean"))
                    .child(legend(p, p.lime, "Working now"))
                    .child(legend(p, p.amber, "Needs your answer"))
                    .child(legend(p, p.foliage, "Done"))
                    .child(legend(p, p.foliage, "Interrupted: crown cut flat"))
                    .child(legend(p, p.coral, "Failed: bare, coral ends"))
                    .child(legend(p, p.wood, "Archived: a stump"))
                    .child(legend(p, p.wood, "Extra roots: its subagents"))
                    .child(
                        div()
                            .pt_1()
                            .text_xs()
                            .text_color(p.muted)
                            .child(format!("The more faded a tree, the longer nobody touched it. {rows}")),
                    )
                    .when(self.cut, |panel| {
                        let text = format!("Only the newest {MOST} sessions are shown and counted.");
                        panel.child(div().text_xs().text_color(p.muted).child(text))
                    })
                    .when(state.playhead.is_some(), |panel| {
                        panel.child(div().text_xs().text_color(p.amber).child(
                            "You are looking at the past. Later sessions are hidden. Sizes and states are today's.",
                        ))
                    })
                    .when(state.demo.is_some(), |panel| {
                        panel.child(
                            div()
                                .text_xs()
                                .text_color(p.faint)
                                .child("Most trees here are samples, so the demo has some history."),
                        )
                    }),
            ),
        )
    }

    /// The plots of the open session and of the one under the pointer.
    fn marks(&self, p: Palette, cx: &Context<Self>) -> Vec<([V2; 4], gpui_kit::Hsla)> {
        let active = self.state.read(cx).active.clone();
        let open = self.order.iter().position(|ix| Some(&self.plants[*ix].id) == active.as_ref());
        let marks = [(self.hover.map(|(spot, _)| spot), p.muted), (open, p.text)];
        let square = |spot: usize| {
            let middle = self.land.spots[spot];
            [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .map(|(x, z)| self.eye.camera.project(v3(middle.x + x * 4.6, 0.0, middle.y + z * 4.6)))
        };
        marks.into_iter().filter_map(|(spot, color)| Some((square(spot?), color))).collect()
    }
}

/// "3 days", "2h 05m".
fn span_of(ms: f64) -> String {
    let days = (ms / 86_400_000.0) as u64;
    if days < 2 { words::duration(ms) } else { format!("{days} days") }
}

fn money(dollars: f64) -> String {
    if dollars > 0.0 && dollars < 0.01 { "Under $0.01".into() } else { format!("${dollars:.2}") }
}

fn compact(count: f64) -> String {
    match count {
        1e9.. => format!("{:.1}B", count / 1e9),
        1e6.. => format!("{:.1}M", count / 1e6),
        1e3.. => format!("{:.0}k", count / 1e3),
        _ => format!("{count:.0}"),
    }
}

impl Render for Forest {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step(window, cx);
        let p = Palette::of(cx);
        if self.plants.is_empty() {
            return message(p, "No sessions in this project yet. The first one you start grows the first tree.")
                .into_any_element();
        }
        let (faces, marks) = (self.faces.clone(), self.marks(p, cx));
        let canvas = self.eye.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            let land = faces.iter().take_while(|face| face.tree == LAND).count();
            faces[..land].iter().for_each(|face| shapes.face(face.corners, p.tone(&face.tone)));
            for (corners, color) in marks {
                (0..4).for_each(|ix| shapes.line(corners[ix], corners[(ix + 1) % 4], 1.5, color));
            }
            faces[land..].iter().for_each(|face| shapes.face(face.corners, p.tone(&face.tone)));
            shapes.paint(window);
        });
        let scene = div()
            .id("forest-scene")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .when(self.hover.is_some(), |scene| scene.cursor_pointer())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, _| this.eye.down(event)))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.eye.cancel()))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.eye.scroll(event);
                this.hover = None;
                cx.notify();
            }))
            .child(canvas)
            .children(self.labels(p))
            .children(self.hover.map(|(spot, at)| self.tip(p, spot, at)))
            .child(
                h_flex().absolute().left_3().bottom_3().occlude().child(
                    Button::new("forest-fit")
                        .ghost()
                        .small()
                        .icon(Icon::empty().path("icons/maximize.svg"))
                        .tooltip("Show the whole forest")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.eye.camera.yaw.target = YAW;
                            this.eye.camera.pitch.target = PITCH;
                            this.fit = true;
                            cx.notify();
                        })),
                ),
            );
        h_flex().size_full().items_stretch().child(scene).child(self.panel(p, cx)).into_any_element()
    }
}
