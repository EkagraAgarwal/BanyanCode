//! The trunk of the open session cut across: one ring per turn.

use std::rc::Rc;

use banyan_client::lab::rings::{self as data, Turn};
use banyan_client::{Change, Id, ToolKind};
use banyan_scene::lab::rings::{Cell, Mark, Ring, Run, Table, Trunk, scale, table};
use banyan_scene::math::{Rng, V2, v2};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, Hsla, MouseButton, MouseMoveEvent, MouseUpEvent, SharedString, Subscription, Window, div, px,
};

use super::eye::Eye;
use super::parts::{card, fact, legend, message};
use super::{Kit, LabView};
use crate::paint::{Shapes, lit, mix};
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

pub const VIEW: LabView = LabView {
    id: "rings",
    name: "Growth rings",
    about: "The open session as a cut trunk: one ring for every message you sent, as thick as the work it caused. \
            Failures show as scars.",
    icon: "icons/circle-dot-dashed.svg",
    open: |kit, window, cx| cx.new(|cx| Rings::new(kit, window, cx)).into(),
};

/// Cells from the middle to the bark of the largest trunk.
const RADIUS: f32 = 44.0;
/// Subagents that get a stump of their own.
const STUMPS: usize = 14;
const LABEL: V2 = v2(124.0, 38.0);
const TIP: (f32, f32) = (272.0, 190.0);
const KINDS: [(ToolKind, &str); 8] = [
    (ToolKind::Read, "Reading"),
    (ToolKind::Search, "Searching"),
    (ToolKind::Edit, "Editing"),
    (ToolKind::Shell, "Commands"),
    (ToolKind::Verify, "Checks"),
    (ToolKind::Web, "Web"),
    (ToolKind::Agent, "Delegating"),
    (ToolKind::Other, "Other tools"),
];

/// The lead or one subagent.
struct Stem {
    id: Id,
    name: SharedString,
    live: bool,
    /// What it had done at the moment being looked at.
    turns: Vec<Turn>,
    /// And up to now, so the trunk keeps its place and scale while the time machine moves.
    all: Vec<Turn>,
    trunk: Trunk,
    whole: Trunk,
    runs: Rc<Vec<Run>>,
}

struct Rings {
    state: Entity<AppState>,
    /// Only its size and place are used: a cut trunk is looked at from straight above.
    eye: Eye,
    by_tokens: bool,
    stems: Vec<Stem>,
    /// Subagents beyond the ones shown.
    more: usize,
    story: SharedString,
    /// Older messages have not been loaded.
    older: bool,
    sample: bool,
    table: Table,
    room: V2,
    stale: bool,
    hover: Option<(usize, usize, V2)>,
    _subscriptions: Vec<Subscription>,
}

impl Rings {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&kit.state, |this, _, signal, cx| {
                let shows = match signal {
                    Signal::Store(
                        Change::Sessions | Change::Session(_) | Change::Transcript(_) | Change::Message { .. },
                    ) => true,
                    Signal::Active | Signal::Playhead => true,
                    _ => false,
                };
                if shows {
                    this.stale = true;
                    cx.notify();
                }
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        Self {
            state: kit.state,
            eye: Eye::new(0.0, 0.0),
            by_tokens: false,
            stems: Vec::new(),
            more: 0,
            story: SharedString::default(),
            older: false,
            sample: false,
            table: Table::default(),
            room: V2::default(),
            stale: true,
            hover: None,
            _subscriptions: subscriptions,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        let state = self.state.read(cx);
        let family = state.family();
        let moment = state.playhead;
        self.sample = false;
        self.older = state.active.as_ref().is_some_and(|id| {
            state.store.transcript(id).is_some_and(|transcript| transcript.older.is_some())
        });
        let mut stems = Vec::new();
        for (ix, id) in family.iter().enumerate() {
            let Some(session) = state.store.session(id) else { continue };
            let messages = state.store.transcript(id).map(|known| known.messages.as_slice()).unwrap_or_default();
            let (mut all, mut turns) = (data::turns(messages, None), data::turns(messages, moment));
            if ix == 0 && state.demo.is_some() && all.len() < 4 {
                let older = data::demo(session.info.time.created);
                self.sample = true;
                let shown = older.iter().filter(|turn| turn.start <= state.moment()).cloned();
                turns.splice(0..0, shown);
                all.splice(0..0, older);
            }
            if ix > 0 && turns.iter().all(|turn| turn.calls.is_empty()) {
                continue;
            }
            stems.push(Stem {
                id: id.clone(),
                name: session.info.title.clone().filter(|title| !title.is_empty()).unwrap_or("Untitled".into()).into(),
                live: moment.is_none() && session.run.is_live(),
                turns,
                all,
                trunk: Trunk::default(),
                whole: Trunk::default(),
                runs: Rc::default(),
            });
        }
        self.more = stems.len().saturating_sub(STUMPS + 1);
        stems.truncate(STUMPS + 1);
        let by_tokens = self.by_tokens;
        let whole: Vec<Vec<Ring>> = stems.iter().map(|stem| rings(&stem.all, by_tokens)).collect();
        // Long sessions get finer cells, because every turn needs room for a ring.
        let turns = stems.iter().map(|stem| stem.all.len()).max().unwrap_or(0);
        let scale = scale(&whole, RADIUS.max(turns as f32 * 2.2 + 12.0));
        for (stem, whole) in stems.iter_mut().zip(whole) {
            let shown = rings(&stem.turns, by_tokens);
            let seed = Rng::from_text(&stem.id).unit();
            stem.whole = Trunk::new(&whole, scale, seed);
            stem.trunk = Trunk::new(&shown, scale, seed);
            stem.runs = Rc::new(stem.trunk.runs(&shown));
        }
        self.story = stems.first().map(|stem| data::story(&stem.turns)).unwrap_or_default().into();
        self.stems = stems;
        self.hover = None;
        self.room = V2::default();
    }

    fn step(&mut self, cx: &mut Context<Self>) {
        self.eye.tick();
        if self.stale {
            self.refresh(cx);
        }
        let room = self.eye.size();
        if self.eye.placed() && room != self.room {
            let radii: Vec<f32> = self.stems.iter().map(|stem| stem.whole.radius()).collect();
            let edge = v2(20.0, 14.0);
            self.table = table(&radii, room - edge * 2.0, LABEL);
            self.table.middles.iter_mut().for_each(|middle| {
                *middle = *middle + edge;
                // Whole pixels keep the edges of the cells sharp.
                (middle.x, middle.y) = (middle.x.round(), middle.y.round());
            });
            self.room = room;
        }
    }

    /// The trunk and ring under the pointer.
    fn at(&self, at: V2) -> Option<(usize, usize)> {
        self.stems.iter().zip(&self.table.middles).enumerate().find_map(|(ix, (stem, middle))| {
            let ring = stem.trunk.ring_at((at - *middle) / self.table.cell.max(0.1))?;
            Some((ix, ring))
        })
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.eye.local(event.position);
        let hover = self.at(at).map(|(stem, ring)| (stem, ring, at));
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let hit = self.at(self.eye.local(event.position));
        let Some((stem, ring)) = hit else { return self.state.update(cx, |state, cx| state.seek(None, cx)) };
        let to = self.stems[stem].turns[ring].end;
        // The last ring of the lead is the present, and a second click leads back there.
        let last = stem == 0 && ring + 1 == self.stems[0].all.len();
        self.state.update(cx, |state, cx| {
            let next = (state.playhead != Some(to) && !last).then_some(to);
            state.seek(next, cx);
        });
    }

    fn tip(&self, p: Palette, (stem, ring, at): (usize, usize, V2)) -> Option<impl IntoElement + use<>> {
        let stem = self.stems.get(stem)?;
        let turn = stem.turns.get(ring)?;
        let view = self.eye.size();
        let left = if at.x + 18.0 + TIP.0 < view.x { at.x + 18.0 } else { (at.x - 18.0 - TIP.0).max(4.0) };
        let top = (at.y + 14.0).min(view.y - TIP.1).max(4.0);
        let words = match turn.words(110) {
            words if words.is_empty() => "It began before the messages that are loaded.".into(),
            words => words,
        };
        let running = stem.live && ring + 1 == stem.turns.len();
        let lasted = words::duration((if running { now() } else { turn.end }) - turn.start);
        let failed = if turn.broke { format!("{}, and the turn itself", turn.failed()) } else { turn.failed().to_string() };
        let heading = format!("Turn {} of {}", ring + 1, stem.all.len());
        Some(
            card(p)
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(TIP.0))
                .gap_1()
                .text_xs()
                .child(div().text_color(p.muted).child(heading))
                .child(div().text_sm().line_clamp(3).child(words))
                .child(fact(p, if running { "Running for" } else { "Took" }, lasted))
                .child(fact(p, "Steps", turn.calls.len().to_string()))
                .child(fact(p, "Failed", failed))
                .when(turn.asked() > 0, |tip| tip.child(fact(p, "Asked you", format!("{} times", turn.asked()))))
                .child(fact(p, "Cost", format!("${:.2}", turn.cost)))
                .child(fact(p, "Tokens", compact(turn.tokens)))
                .when(turn.sample, |tip| tip.child(div().text_color(p.faint).child("Sample turn for the demo"))),
        )
    }

    /// Names under the subagents' stumps. The large trunk needs none, it is the open session.
    fn labels(&self, p: Palette, cx: &mut Context<Self>) -> Vec<impl IntoElement + use<>> {
        let focus = self.state.read(cx).focus.clone();
        let stumps = self.stems.iter().zip(&self.table.middles).skip(1);
        stumps
            .map(|(stem, middle)| {
                let steps: usize = stem.turns.iter().map(|turn| turn.calls.len()).sum();
                let failed: usize = stem.turns.iter().map(Turn::failed).sum();
                let mut facts = if steps == 1 { "1 step".to_owned() } else { format!("{steps} steps") };
                if failed > 0 {
                    facts.push_str(&format!(", {failed} failed"));
                }
                let id = stem.id.clone();
                v_flex()
                    .id(SharedString::from(format!("stump-{}", stem.id)))
                    .absolute()
                    .left(px(middle.x - LABEL.x * 0.5))
                    .top(px(middle.y + stem.whole.radius() * self.table.cell + 3.0))
                    .w(px(LABEL.x))
                    .px_1()
                    .rounded(px(6.))
                    .items_center()
                    .cursor_pointer()
                    .occlude()
                    .when(focus.as_ref() == Some(&stem.id), |label| label.bg(p.lifted))
                    .hover(|label| label.bg(p.lifted))
                    .text_xs()
                    .line_height(px(16.))
                    .child(div().max_w_full().truncate().child(stem.name.clone()))
                    .child(div().text_color(p.muted).child(facts))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.state.update(cx, |state, cx| state.focus_on(Some(id), cx));
                    }))
            })
            .collect()
    }

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let (past, session) = (state.playhead.is_some(), state.active.clone());
        let thickness = |tokens: bool, name: &'static str, tip: &'static str| {
            Button::new(name)
                .ghost()
                .xsmall()
                .label(name)
                .tooltip(tip)
                .selected(self.by_tokens == tokens)
                .on_click(cx.listener(move |this, _, _, cx| {
                    (this.by_tokens, this.stale) = (tokens, true);
                    cx.notify();
                }))
        };
        let note = |text: String| div().text_xs().text_color(p.muted).child(text);
        v_flex()
            .flex_none()
            .px_4()
            .pt_3()
            .gap_1p5()
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(div().flex_1().min_w_0().text_size(px(15.)).child(self.story.clone()))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .child(div().text_xs().text_color(p.muted).child("Thickness"))
                            .child(thickness(false, "Steps", "Thicker rings made more tool calls"))
                            .child(thickness(true, "Tokens", "Thicker rings used more tokens")),
                    ),
            )
            .when(past, |header| {
                header.child(
                    h_flex()
                        .gap_2()
                        .child(div().text_xs().text_color(p.amber).child("You are looking at the past."))
                        .child(Button::new("rings-live").xsmall().label("Back to now").on_click(cx.listener(
                            |this, _, _, cx| this.state.update(cx, |state, cx| state.seek(None, cx)),
                        ))),
                )
            })
            .when(self.older, |header| {
                header.child(
                    h_flex()
                        .gap_2()
                        .child(note("Older turns of this session are not loaded, so the middle is missing.".into()))
                        .child(Button::new("rings-older").xsmall().label("Load older turns").on_click(cx.listener(
                            move |this, _, _, cx| {
                                let Some(id) = &session else { return };
                                this.state.update(cx, |state, cx| state.load_older(id, cx));
                            },
                        ))),
                )
            })
            .when(self.sample, |header| {
                header.child(note("The demo session has one turn, so the inner rings are samples.".into()))
            })
            .when(self.more > 0, |header| {
                header.child(note(format!("{} more subagents are not shown.", self.more)))
            })
    }

    /// Only what appears in the picture.
    fn legend(&self, p: Palette) -> impl IntoElement + use<> {
        let calls = || self.stems.iter().flat_map(|stem| &stem.turns).flat_map(|turn| &turn.calls);
        let kinds = KINDS.iter().filter(|(kind, _)| calls().any(|call| call.kind == *kind && !call.failed && !call.asked));
        h_flex()
            .flex_none()
            .flex_wrap()
            .px_4()
            .pb_3()
            .gap_x_4()
            .gap_y_1()
            .children(kinds.map(|(kind, name)| legend(p, p.tool(*kind), *name)))
            .when(calls().any(|call| call.failed), |row| row.child(legend(p, p.coral, "Failed")))
            .when(calls().any(|call| call.asked), |row| {
                row.child(legend(p, p.bg, "Gap: it asked you").child(div()))
            })
            .child(legend(p, wood(p), "No steps"))
            .child(div().text_xs().text_color(p.faint).child(
                "Oldest in the middle. Each ring reads clockwise from the top. Click one to go to that moment.",
            ))
    }
}

fn rings(turns: &[Turn], by_tokens: bool) -> Vec<Ring> {
    turns
        .iter()
        .map(|turn| Ring {
            work: if by_tokens { turn.tokens as f32 / 1_000.0 } else { turn.calls.len() as f32 },
            marks: turn
                .calls
                .iter()
                .map(|call| match call {
                    call if call.asked => Mark::Gap,
                    call if call.failed => Mark::Scar,
                    call => Mark::Kind(KINDS.iter().position(|(kind, _)| *kind == call.kind).unwrap_or(7) as u8),
                })
                .collect(),
        })
        .collect()
}

fn wood(p: Palette) -> Hsla {
    mix(p.wood, p.bg, 0.45)
}

fn color_of(p: Palette, cell: Cell, live: bool) -> Hsla {
    match cell {
        Cell::Wood => wood(p),
        Cell::Line => mix(p.wood, p.bg, 0.82),
        Cell::Bark if live => p.lime,
        Cell::Bark => p.wood,
        Cell::Mark(Mark::Kind(kind)) => p.tool(KINDS.get(kind as usize).map_or(ToolKind::Other, |(kind, _)| *kind)),
        Cell::Mark(Mark::Scar) => p.coral,
        Cell::Mark(Mark::Gap) => p.bg,
    }
}

fn compact(count: f64) -> String {
    match count {
        1e6.. => format!("{:.1}M", count / 1e6),
        1e3.. => format!("{:.0}k", count / 1e3),
        _ => format!("{count:.0}"),
    }
}

impl Render for Rings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step(cx);
        let p = Palette::of(cx);
        if self.stems.is_empty() {
            return message(p, "Open a session to read its rings.").into_any_element();
        }
        let hover = self.hover.map(|(stem, ring, _)| (stem, ring));
        let trunks = self.stems.iter().zip(&self.table.middles).enumerate();
        let trunks: Vec<_> = trunks
            .map(|(ix, (stem, middle))| {
                let lit = hover.filter(|(stem, _)| *stem == ix).map(|(_, ring)| ring);
                let cut = stem.turns.len() < stem.all.len();
                (stem.runs.clone(), *middle, stem.live, lit, cut.then(|| stem.whole.radius()))
            })
            .collect();
        let cell = self.table.cell;
        let canvas = self.eye.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            for (runs, middle, live, lit_ring, whole) in &trunks {
                if let Some(radius) = whole {
                    ghost(&mut shapes, *middle, radius * cell, p.line_strong);
                }
                let mut order: Vec<(Hsla, &Run)> = runs
                    .iter()
                    .map(|run| {
                        let color = color_of(p, run.cell, *live);
                        let raised = lit_ring.is_some() && run.ring == *lit_ring;
                        let light = 1.0 + run.grain as f32 * 0.05;
                        (if raised { mix(lit(color, light), p.text, 0.28) } else { lit(color, light) }, run)
                    })
                    .collect();
                // Cells never overlap, so one path per colour is enough.
                order.sort_by_key(|(color, _)| u32::from(color.to_rgb()));
                for (color, run) in order {
                    let from = *middle + v2(run.x as f32 - 0.5, run.y as f32 - 0.5) * cell;
                    let to = from + v2(run.len as f32, 1.0) * cell;
                    shapes.face([from, v2(to.x, from.y), to, v2(from.x, to.y)], color);
                }
            }
            shapes.paint(window);
        });
        let scene = div()
            .id("rings-scene")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .when(self.hover.is_some(), |scene| scene.cursor_pointer())
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .child(canvas)
            .children(self.labels(p, cx))
            .children(self.hover.and_then(|hover| self.tip(p, hover)));
        v_flex().size_full().child(self.header(p, cx)).child(scene).child(self.legend(p)).into_any_element()
    }
}

/// Where the bark is today, while the picture shows the past.
fn ghost(shapes: &mut Shapes, middle: V2, radius: f32, color: Hsla) {
    const DOTS: usize = 72;
    for dot in 0..DOTS {
        let angle = dot as f32 / DOTS as f32 * std::f32::consts::TAU;
        let at = middle + v2(angle.cos(), angle.sin()) * radius;
        shapes.line(at - v2(1.5, 0.0), at + v2(1.5, 0.0), 3.0, color);
    }
}
