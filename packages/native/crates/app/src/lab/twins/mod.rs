//! Side by side: two sessions as two trees on one scale and one clock.

mod bars;
mod half;
mod load;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use banyan_client::lab::twins::{Attempt, Kin, Pair, demo, pairs, verdict};
use banyan_client::store::Store;
use banyan_client::{Change, Id, Millis, Outcome};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, Div, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    SharedString, Subscription, Window, canvas, div, fill, point, px, size,
};

use self::half::Half;
use super::parts::message;
use super::{Kit, LabView};
use crate::paint::Shapes;
use crate::settings::Settings;
use crate::state::{AppState, Signal, now};
use crate::theme::Palette;
use crate::words;

pub const VIEW: LabView = LabView {
    id: "twins",
    name: "Side by side",
    about: "Two attempts at one task as two trees on the same scale and clock, with the real numbers between them.",
    icon: "icons/scale.svg",
    open: |kit, window, cx| cx.new(|cx| Twins::new(kit, window, cx)).into(),
};

/// Seconds a replay takes, however long the runs were.
const REPLAY: f64 = 14.0;
const SUGGESTIONS: usize = 3;
/// Sessions in a menu. Older ones are rarely worth a comparison.
const LISTED: usize = 24;
/// Below this width the numbers move under the trees.
const NARROW: f32 = 780.0;

pub struct Twins {
    state: Entity<AppState>,
    /// Alike sessions to look at in the demo, which has none of its own.
    invented: Option<Store>,
    suggestions: Vec<Pair>,
    pair: Option<Pair>,
    /// The user chose this pair, so it stays when another session opens.
    chosen: bool,
    halves: [Half; 2],
    /// Work done on both clocks. None shows the end.
    moment: Option<Millis>,
    playing: Option<Instant>,
    turn: (f32, f32),
    drag: Option<(Point<Pixels>, bool)>,
    /// Sessions being fetched, or why that failed.
    fetching: HashMap<Id, Option<SharedString>>,
    stale: bool,
    track: Rc<Cell<Bounds<Pixels>>>,
    scrubbing: bool,
    whole: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl Twins {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe(&kit.state, |twins, _, signal, cx| {
                let matters = match signal {
                    Signal::Store(Change::Message { session, .. } | Change::Transcript(session)) => {
                        twins.shows(session)
                    }
                    Signal::Store(Change::Sessions | Change::Session(_)) | Signal::Active | Signal::Connection => true,
                    _ => false,
                };
                if matters {
                    twins.stale = true;
                    cx.notify();
                }
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        let invented = kit.state.read(cx).demo.is_some().then(|| demo::store(now()).0);
        Self {
            state: kit.state,
            invented,
            suggestions: Vec::new(),
            pair: None,
            chosen: false,
            halves: Default::default(),
            moment: None,
            playing: None,
            turn: (0.0, 0.0),
            drag: None,
            fetching: HashMap::new(),
            stale: true,
            track: Rc::default(),
            scrubbing: false,
            whole: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    fn shows(&self, session: &Id) -> bool {
        self.halves.iter().flat_map(|half| &half.attempt.agents).any(|agent| agent.id == *session)
            || self.pair.as_ref().is_some_and(|pair| pair.left == *session || pair.right == *session)
    }

    fn store<'a>(&'a self, state: &'a AppState, id: &Id) -> &'a Store {
        self.invented.as_ref().filter(|store| store.session(id).is_some()).unwrap_or(&state.store)
    }

    /// Takes over what changed: the suggestions, the pair and both sides.
    fn sync(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        let entity = self.state.clone();
        let state = entity.read(cx);
        let project = state
            .active
            .as_ref()
            .and_then(|id| state.store.session(id))
            .or_else(|| state.store.roots().first().copied())
            .map(|session| session.info.project.clone());
        let mut found = self.invented.as_ref().map(|store| pairs(store, None, SUGGESTIONS)).unwrap_or_default();
        found.extend(pairs(&state.store, project.as_deref(), SUGGESTIONS));
        found.truncate(SUGGESTIONS);
        self.suggestions = found;
        let there = |id: &Id| self.store(state, id).session(id).is_some();
        if !self.pair.as_ref().is_some_and(|pair| self.chosen && there(&pair.left) && there(&pair.right)) {
            self.pair = self.suggestions.first().cloned();
            self.chosen = false;
        }
        let Some(pair) = self.pair.clone() else { return };
        let sides = [pair.left, pair.right].map(|id| {
            let store = self.store(state, &id);
            let loaded = store.transcript(&id).is_some_and(|known| known.loaded);
            (Attempt::of(store, &id, now()), loaded)
        });
        for (half, (attempt, loaded)) in self.halves.iter_mut().zip(sides) {
            let id = attempt.id.clone();
            half.set(attempt, loaded);
            if let Some(id) = id {
                Self::fetch(&self.state, &mut self.fetching, id, cx);
            }
        }
        let moment = self.moment();
        self.halves.iter_mut().for_each(|half| half.seek(moment));
    }

    /// Loads all steps of a real session once. The open one has only its newest page.
    fn fetch(
        state: &Entity<AppState>,
        fetching: &mut HashMap<Id, Option<SharedString>>,
        id: Id,
        cx: &mut Context<Self>,
    ) {
        let Some(api) = state.read(cx).api.clone() else { return };
        if fetching.contains_key(&id) {
            return;
        }
        fetching.insert(id.clone(), None);
        let state = state.clone();
        cx.spawn(async move |this, cx| {
            if let Err(error) = load::steps(state, api, id.clone(), cx).await {
                this.update(cx, |twins, cx| {
                    twins.fetching.insert(id, Some(error.to_string().into()));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// The longer of both runs.
    fn end(&self) -> Millis {
        self.halves.iter().map(|half| half.attempt.total).fold(0.0, f64::max)
    }

    fn moment(&self) -> Millis {
        self.moment.unwrap_or_else(|| self.end())
    }

    fn seek(&mut self, to: Option<Millis>, cx: &mut Context<Self>) {
        self.moment = to.map(|to| to.clamp(0.0, self.end()));
        let moment = self.moment();
        self.halves.iter_mut().for_each(|half| half.seek(moment));
        cx.notify();
    }

    fn choose(&mut self, pair: Pair, cx: &mut Context<Self>) {
        (self.pair, self.chosen) = (Some(pair), true);
        (self.moment, self.playing) = (None, None);
        self.stale = true;
        cx.notify();
    }

    fn pick(&mut self, side: usize, id: Id, cx: &mut Context<Self>) {
        let Some(mut pair) = self.pair.clone() else { return };
        let slot = if side == 0 { &mut pair.left } else { &mut pair.right };
        *slot = id;
        let state = self.state.read(cx);
        let same = std::ptr::eq(self.store(state, &pair.left), self.store(state, &pair.right));
        let store = self.store(state, &pair.left);
        pair.kin =
            if same { banyan_client::lab::twins::pairs::kin(store, &pair.left, &pair.right) } else { Kin::Different };
        self.choose(pair, cx);
    }

    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stale {
            self.sync(cx);
        }
        let effects = Settings::get(cx).effects;
        if !effects.motion {
            self.playing = None;
        }
        if let Some(last) = self.playing {
            let end = self.end();
            let next = self.moment() + last.elapsed().as_secs_f64().min(0.2) * end / REPLAY;
            self.playing = (next < end).then(Instant::now);
            self.seek((next < end).then_some(next), cx);
        }
        if !effects.three_d {
            self.turn = (0.0, 0.0);
        }
        // Both trees take the zoom of the larger one and stand on the same line.
        let extents = [self.halves[0].extent(), self.halves[1].extent()];
        let reach = extents[0].0.max(extents[1].0);
        let (low, high) = (extents[0].1.min(extents[1].1), extents[0].2.max(extents[1].2));
        let fits = self.halves.iter().map(|half| {
            let room = half.room();
            ((room.x - 16.0).max(40.0) / (reach * 1.8)).min((room.y - 16.0).max(40.0) / ((high - low + 0.9) * 0.9))
        });
        let zoom = fits.fold(f32::INFINITY, f32::min);
        let (moment, playing) = (self.moment(), self.playing.is_some());
        for half in &mut self.halves {
            half.draw(moment, zoom, (low + high) * 0.5, self.turn, playing);
        }
        if playing {
            window.request_animation_frame();
        }
    }

    /// A place to draw that knows its size and draws the view again when that changes.
    fn measured(
        bounds: Rc<Cell<Bounds<Pixels>>>,
        cx: &Context<Self>,
        paint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> AnyElement {
        let this = cx.entity();
        canvas(
            move |now, window, _| {
                if bounds.replace(now) != now {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            move |bounds, _, window, cx| paint(bounds, window, cx),
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    fn suggestions(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let chips = self.suggestions.iter().enumerate().map(|(ix, pair)| {
            let store = self.store(state, &pair.right);
            let title = |id: &Id| store.session(id).and_then(|one| one.info.title.clone()).unwrap_or_default();
            let text = match pair.kin {
                Kin::Different => "Two different tasks".to_owned(),
                kin => format!("{}: {}", kin.label(), clip(&title(&pair.left), 44)),
            };
            let pair = pair.clone();
            Button::new(("twins-pair", ix))
                .small()
                .label(text)
                .selected(self.pair.as_ref().is_some_and(|now| now.left == pair.left && now.right == pair.right))
                .on_click(cx.listener(move |twins, _, _, cx| twins.choose(pair.clone(), cx)))
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_2()
            .px_4()
            .py_2()
            .child(div().text_xs().text_color(p.muted).child("Worth comparing"))
            .children(chips)
    }

    fn menu(&self, side: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let current = self.halves[side].attempt.id.clone();
        let project = current
            .as_ref()
            .and_then(|id| self.store(state, id).session(id))
            .map(|session| session.info.project.clone());
        let invented = self.invented.iter().flat_map(|store| store.roots());
        let listed: Vec<(Id, SharedString)> = invented
            .chain(state.store.roots())
            .filter(|session| project.as_ref().is_none_or(|project| session.info.project == *project))
            .take(LISTED)
            .map(|session| {
                let title = session.info.title.clone().unwrap_or_else(|| "Untitled session".into());
                let model = session.info.model.as_ref().map(|model| format!(", {}", model.id)).unwrap_or_default();
                (session.info.id.clone(), format!("{}{model}", clip(&title, 52)).into())
            })
            .collect();
        let view = cx.entity().downgrade();
        let title = clip(&self.halves[side].attempt.title, 34);
        Button::new(("twins-side", side))
            .ghost()
            .small()
            .label(title)
            .dropdown_caret(true)
            .tooltip(if side == 0 { "Pick the left session" } else { "Pick the right session" })
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let menu = menu.scrollable(true).max_h(px(380.));
                listed.iter().fold(menu, |menu, (id, label)| {
                    let (view, picked) = (view.clone(), id.clone());
                    menu.item(PopupMenuItem::new(label.clone()).checked(current.as_ref() == Some(id)).on_click(
                        move |_, _, cx| {
                            view.update(cx, |twins, cx| twins.pick(side, picked.clone(), cx)).ok();
                        },
                    ))
                })
            })
    }

    fn side(&self, side: usize, p: Palette, cx: &mut Context<Self>) -> Div {
        let half = &self.halves[side];
        let attempt = &half.attempt;
        let moment = self.moment();
        let helpers = attempt.agents.len().saturating_sub(1);
        let (tone, state) = match attempt.outcome {
            _ if attempt.running => (p.lime, "Works now"),
            _ if moment < attempt.total => (p.lime, "Still working here"),
            Some(Outcome::Failed) => (p.coral, "Stopped with an error"),
            Some(Outcome::Interrupted) => (p.amber, "Was stopped"),
            _ => (p.moss, "Finished"),
        };
        let helpers = match helpers {
            0 => String::new(),
            1 => ", 1 helper".to_owned(),
            count => format!(", {count} helpers"),
        };
        let failed = attempt.id.as_ref().and_then(|id| self.fetching.get(id).cloned()).flatten();
        let body = if half.loaded {
            let twins = cx.entity();
            let picture = Self::measured(half.bounds.clone(), cx, move |bounds, window, cx| {
                let mut shapes = Shapes::new(bounds.origin, p);
                twins.read(cx).halves[side].voxels.drawn().iter().for_each(|facet| shapes.facet(facet));
                shapes.paint(window);
            });
            self.turning(side, cx).child(picture).into_any_element()
        } else {
            let text = failed.map_or("Loading its steps".into(), |why| format!("Could not load its steps: {why}"));
            message(p, text).into_any_element()
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .child(
                v_flex()
                    .flex_none()
                    .items_center()
                    .child(self.menu(side, cx))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_xs()
                            .text_color(p.muted)
                            .child(format!("{}{helpers}", attempt.model)),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .text_xs()
                            .text_color(p.muted)
                            .child(div().size(px(6.)).rounded_full().bg(tone))
                            .child(state),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body))
    }

    /// Dragging either tree turns both, a click opens the agent under the pointer.
    fn turning(&self, side: usize, cx: &mut Context<Self>) -> gpui_kit::Stateful<Div> {
        div()
            .id(("twins-tree", side))
            .relative()
            .size_full()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|twins, event: &MouseDownEvent, _, _| twins.drag = Some((event.position, false))),
            )
            .on_mouse_move(cx.listener(|twins, event: &MouseMoveEvent, _, cx| {
                let Some((from, moved)) = twins.drag else { return };
                let by = event.position - from;
                let (x, y) = (f32::from(by.x), f32::from(by.y));
                if (!moved && x.hypot(y) < 4.0) || !Settings::get(cx).effects.three_d {
                    return;
                }
                twins.turn = (twins.turn.0 + x * 0.008, (twins.turn.1 + y * 0.006).clamp(-0.1, 1.2));
                twins.drag = Some((event.position, true));
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|twins, _: &MouseUpEvent, _, _| twins.drag = None))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |twins, event: &MouseUpEvent, _, cx| {
                    let clicked = twins.drag.take().is_some_and(|(_, moved)| !moved);
                    let agent = twins.halves[side].agent_at(event.position).filter(|_| clicked);
                    let Some(agent) = agent else { return };
                    twins.state.update(cx, |state, cx| {
                        if state.store.session(&agent).is_some() {
                            state.open(agent, cx);
                        }
                    });
                }),
            )
    }

    fn numbers(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let moment = self.moment();
        let now = [self.halves[0].attempt.after(moment), self.halves[1].attempt.after(moment)];
        let end = [self.halves[0].attempt.after(f64::INFINITY), self.halves[1].attempt.after(f64::INFINITY)];
        let both = banyan_client::lab::twins::pairs::shared(&now[0].files, &now[1].files);
        let alone = [0, 1].map(|side: usize| now[side].files.len() - both.len());
        let rows = both.iter().enumerate().map(|(ix, path)| {
            let target = path.clone();
            div()
                .id(("twins-file", ix))
                .px_2()
                .py_0p5()
                .rounded(px(5.))
                .text_xs()
                .truncate()
                .cursor_pointer()
                .hover(|row| row.bg(p.lifted))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new("Ask about this file").build(window, cx)
                })
                .child(path.clone())
                .on_click(cx.listener(move |twins, _, _, cx| {
                    twins.state.update(cx, |state, cx| state.ask(&target, cx));
                }))
        });
        v_flex().gap_3().child(bars::bars(p, &now, &end)).child(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .justify_between()
                        .text_xs()
                        .child(div().text_color(p.muted).child(format!("{} only left", alone[0])))
                        .child(div().font_medium().child(format!("{} edited by both", both.len())))
                        .child(div().text_color(p.muted).child(format!("{} only right", alone[1]))),
                )
                .children(rows),
        )
    }

    fn scrubber(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let end = self.end().max(1.0);
        let moment = self.moment();
        let motion = Settings::get(cx).effects.motion;
        let playing = self.playing.is_some();
        let lanes = [0, 1].map(|side: usize| {
            let attempt = &self.halves[side].attempt;
            let steps: Vec<_> = attempt
                .steps
                .iter()
                .map(|step| ((step.at / end) as f32, if step.failed { p.coral } else { p.tool(step.kind) }))
                .collect();
            ((attempt.total / end) as f32, steps)
        });
        let at = (moment / end) as f32;
        let picture = Self::measured(self.track.clone(), cx, move |bounds, window, _| {
            let width = bounds.size.width - px(4.);
            let mut block = |x: f32, y: f32, w: Pixels, h: f32, color| {
                let origin = bounds.origin + point(px(1.) + width * x, px(y));
                window.paint_quad(fill(Bounds::new(origin, size(w, px(h))), color));
            };
            for (lane, (length, steps)) in lanes.iter().enumerate() {
                let y = 5.0 + 17.0 * lane as f32;
                block(0.0, y, width * *length, 12.0, p.line);
                steps.iter().for_each(|(x, color)| block(*x, y, px(3.), 12.0, *color));
                block(*length, y, px(2.), 12.0, p.muted);
            }
            block(at, 0.0, px(2.), 39.0, p.lime);
        });
        let name = |text: &'static str| div().h(px(17.)).text_xs().text_color(p.muted).child(text);
        let track = div()
            .id("twins-track")
            .relative()
            .flex_1()
            .h(px(40.))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|twins, event: &MouseDownEvent, _, cx| {
                    twins.scrubbing = true;
                    twins.scrub(event.position, cx);
                }),
            )
            .on_mouse_move(cx.listener(|twins, event: &MouseMoveEvent, _, cx| {
                if twins.scrubbing && event.pressed_button == Some(MouseButton::Left) {
                    twins.scrub(event.position, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|twins, _: &MouseUpEvent, _, _| twins.scrubbing = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|twins, _: &MouseUpEvent, _, _| twins.scrubbing = false))
            .child(picture);
        h_flex()
            .flex_none()
            .px_4()
            .py_2()
            .gap_3()
            .border_t_1()
            .border_color(p.line)
            .child(
                Button::new("twins-play")
                    .ghost()
                    .small()
                    .disabled(!motion)
                    .icon(Icon::empty().path(if playing { "icons/pause.svg" } else { "icons/play.svg" }))
                    .tooltip(match (motion, playing) {
                        (false, _) => "Motion is off in the settings. Drag the line instead",
                        (_, true) => "Pause",
                        _ => "Play both runs from the start",
                    })
                    .on_click(cx.listener(|twins, _, _, cx| {
                        twins.playing = twins.playing.is_none().then(Instant::now);
                        if twins.playing.is_some() && twins.moment.is_none() {
                            twins.seek(Some(0.0), cx);
                        }
                        cx.notify();
                    })),
            )
            .child(v_flex().flex_none().pt_1().child(name("Left")).child(name("Right")))
            .child(track)
            .child(
                v_flex()
                    .flex_none()
                    .w(px(104.))
                    .child(div().text_sm().font_medium().child(if self.moment.is_some() {
                        format!("After {}", words::duration(moment))
                    } else {
                        "At the end".to_owned()
                    }))
                    .child(div().text_xs().text_color(p.muted).child(format!("of {}", words::duration(end)))),
            )
            .child(Button::new("twins-end").small().label("End").disabled(self.moment.is_none()).on_click(cx.listener(
                |twins, _, _, cx| {
                    twins.playing = None;
                    twins.seek(None, cx);
                },
            )))
    }

    fn scrub(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let bounds = self.track.get();
        let share = f64::from(f32::from(at.x - bounds.origin.x) / f32::from(bounds.size.width).max(1.0));
        self.playing = None;
        self.seek((share < 0.995).then_some(share * self.end()), cx);
    }

    fn words(&self, p: Palette) -> impl IntoElement + use<> {
        let ready = self.halves.iter().all(|half| half.loaded);
        let cut = self.halves.iter().any(|half| half.attempt.cut);
        let kin = self.pair.as_ref().map(|pair| pair.kin);
        let says = if ready { verdict(&self.halves[0].attempt, &self.halves[1].attempt) } else { String::new() };
        let note = match (cut, kin) {
            (true, _) => "Older steps are missing here, so the early numbers are too low.",
            (_, Some(Kin::Different)) => {
                "These are different tasks, so the numbers say little about which went better."
            }
            (_, Some(Kin::Fork)) => "A fork starts with the steps it copied, so both share their beginning.",
            _ => "The clock only counts time an agent worked, so waiting between messages is left out.",
        };
        v_flex()
            .flex_none()
            .px_4()
            .pb_2()
            .items_center()
            .text_center()
            .child(div().text_sm().font_medium().child(says))
            .child(div().text_xs().text_color(p.muted).child(note))
    }
}

fn clip(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    format!("{}…", text.chars().take(most - 1).collect::<String>().trim_end())
}

impl Render for Twins {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step(window, cx);
        let p = Palette::of(cx);
        if self.pair.is_none() {
            return message(p, "This project needs two sessions before there is something to compare.")
                .into_any_element();
        }
        let whole = Self::measured(self.whole.clone(), cx, |_, _, _| {});
        let narrow = self.whole.get().size.width < px(NARROW);
        let numbers = self.numbers(p, cx);
        let trees: AnyElement = if narrow {
            v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    h_flex()
                        .h(px(240.))
                        .flex_none()
                        .items_stretch()
                        .child(self.side(0, p, cx))
                        .child(self.side(1, p, cx)),
                )
                .child(div().flex_1().min_h_0().overflow_y_scrollbar().child(numbers.p_4()))
                .into_any_element()
        } else {
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(self.side(0, p, cx))
                .child(div().w(px(330.)).flex_none().overflow_y_scrollbar().child(numbers.py_2()))
                .child(self.side(1, p, cx))
                .into_any_element()
        };
        v_flex()
            .id("twins")
            .relative()
            .size_full()
            .child(whole)
            .child(self.suggestions(p, cx))
            .child(trees)
            .child(self.words(p))
            .child(self.scrubber(p, cx))
            .into_any_element()
    }
}
