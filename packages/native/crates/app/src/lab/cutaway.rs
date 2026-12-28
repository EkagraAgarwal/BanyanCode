//! Cutaway: one file as a building with its front wall gone, between the files that use it and those it uses.

use std::rc::Rc;

use banyan_client::lab::cutaway::{Neighbour, Section, changed_lines, visits};
use banyan_client::{Change, Millis};
use banyan_scene::anim::Follow;
use banyan_scene::lab::cutaway::{LOWEST, Span, Storey, floors, lane_at, lanes, spread, wire};
use banyan_scene::math::{Rng, V2, v2};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, Hsla, ScrollEvent, SharedString, Subscription, Window, div, px,
};

use super::eye::Eye;
use super::library::Town;
use super::{Kit, LabView, parts};
use crate::paint::{Shapes, lit, mix};
use crate::settings::Settings;
use crate::state::Signal;
use crate::theme::Palette;
use crate::words;

pub const VIEW: LabView = LabView {
    id: "cutaway",
    name: "Cutaway",
    about: "One file as a building with its front wall gone. See which functions the rest of the project \
            leans on, and which floors nobody visits.",
    icon: "icons/door-open.svg",
    open: |kit, window, cx| cx.new(|cx| Cutaway::new(kit, window, cx)).into(),
};

/// Room above and below the building.
const MARGIN: f32 = 40.0;
/// Height of a neighbour with the space under it.
const PITCH: f32 = 30.0;
const BLOCK: f32 = 25.0;
const HITS: usize = 8;
const WALL: f32 = 3.0;
/// How far the building reaches back.
const DEEP: V2 = v2(22.0, -14.0);

#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Floor(usize),
    User(usize),
    Used(usize),
}

/// Where everything stands, in pixels from the top left of the whole drawing.
struct Plan {
    /// Size of the view it was made for.
    size: V2,
    height: f32,
    floors: Vec<Span>,
    /// Left and right edge of each column.
    left: (f32, f32),
    house: (f32, f32),
    right: (f32, f32),
    /// Where the lifts begin.
    shaft: f32,
    /// Middle of each neighbour that found room, in the order of the section.
    users: Vec<f32>,
    used: Vec<f32>,
    /// Neighbour, floor, uses, and the line between them.
    wires: Vec<(Spot, usize, u32, [V2; 4])>,
    /// From floor, to floor, and the pipe.
    pipes: Vec<(usize, usize, [V2; 4])>,
}

/// What agents last did to the file.
struct Visit {
    text: SharedString,
    edit: bool,
    at: Millis,
}

pub struct Cutaway {
    kit: Kit,
    input: Entity<InputState>,
    /// Used for the size of the drawing only.
    eye: Eye,
    town: Option<Rc<Town>>,
    file: Option<u32>,
    section: Section,
    sentence: SharedString,
    plan: Option<Rc<Plan>>,
    follows: bool,
    trail: Vec<u32>,
    hits: Vec<u32>,
    scroll: f32,
    hover: Option<Spot>,
    picked: Option<usize>,
    /// Every line edited in this session, and those of the newest edit.
    edits: Vec<(u32, u32)>,
    newest: Vec<(u32, u32)>,
    /// The newest edit did not say which lines it changed.
    vague: bool,
    visit: Option<Visit>,
    /// The drawing slides in from the side one came from.
    slide: Follow,
    stale: bool,
    _subscriptions: Vec<Subscription>,
}

impl Cutaway {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find a file"));
        let subscriptions = vec![
            cx.subscribe(&kit.state, |view, _, signal, cx| match signal {
                Signal::Store(Change::Inbox(_) | Change::Catalog) => {}
                Signal::Store(_) | Signal::Active | Signal::Playhead => {
                    view.stale = true;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&input, window, |view, input, event, window, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value();
                    let town = view.town.as_ref().filter(|_| !text.trim().is_empty());
                    view.hits = town.map(|town| town.graph.search(text.trim(), HITS)).unwrap_or_default();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(first) = view.hits.first().copied() {
                        view.find(first, window, cx);
                    }
                }
                _ => {}
            }),
            cx.observe(&kit.library, |_, _, cx| cx.notify()),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        Self {
            kit,
            input,
            eye: Eye::new(0.0, 0.0),
            town: None,
            file: None,
            section: Section::default(),
            sentence: SharedString::default(),
            plan: None,
            follows: true,
            trail: Vec::new(),
            hits: Vec::new(),
            scroll: 0.0,
            hover: None,
            picked: None,
            edits: Vec::new(),
            newest: Vec::new(),
            vague: false,
            visit: None,
            slide: Follow::at(0.0),
            stale: true,
            _subscriptions: subscriptions,
        }
    }

    /// Opens the file last touched when following, and marks what was edited in the open one.
    fn sync(&mut self) -> impl FnOnce(&mut Self, &mut Context<Self>) + use<> {
        |view, cx| {
            let Some(town) = view.town.clone() else { return };
            let state = view.kit.state.read(cx);
            let family = state.family();
            let touched: Vec<_> = visits(&state.store, &family, state.playhead)
                .into_iter()
                .flat_map(|visit| visit.paths().into_iter().map(move |path| (visit, path)))
                .filter_map(|(visit, path)| Some((visit, town.file_at(&path)?)))
                .collect();
            if view.follows
                && let Some((_, file)) = touched.last()
                && view.file != Some(*file)
            {
                view.open(&town, *file, 0.0);
            }
            let Some(file) = view.file else { return };
            let path = &town.atlas.files[file as usize].path;
            (view.edits, view.newest, view.visit, view.vague) = (Vec::new(), Vec::new(), None, false);
            for (visit, _) in touched.iter().filter(|(_, other)| *other == file) {
                let info = state.store.session(visit.session).map(|session| &session.info);
                let who = info.and_then(|info| info.title.clone().or_else(|| info.agent.clone()));
                let (verb, _) = words::describe(&visit.tool.name, visit.tool.state.input(), visit.tool.state.is_live());
                let text = format!("{verb} by {}", who.as_deref().unwrap_or("an agent"));
                view.visit = Some(Visit { text: text.into(), edit: visit.is_edit(), at: visit.tool.time.created });
                if visit.is_edit() {
                    view.newest = changed_lines(visit.tool, path);
                    view.vague = view.newest.is_empty();
                    view.edits.extend(view.newest.iter().copied());
                }
            }
        }
    }

    /// Shows another file. `from` is the side it comes in from, or 0 for a plain change.
    fn open(&mut self, town: &Town, file: u32, from: f32) {
        self.section = Section::new(&town.atlas, file);
        self.sentence = self.section.sentence(&town.atlas).into();
        (self.file, self.plan, self.hover, self.picked, self.scroll) = (Some(file), None, None, None, 0.0);
        self.slide = Follow::at(from * 90.0);
        self.slide.target = 0.0;
    }

    /// The user picked a file themselves, so following ends.
    fn go(&mut self, file: u32, from: f32, cx: &mut Context<Self>) {
        let Some(town) = self.town.clone() else { return };
        if let Some(old) = self.file.filter(|old| *old != file) {
            self.trail.push(old);
        }
        self.open(&town, file, from);
        (self.follows, self.stale) = (false, true);
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        let (Some(town), Some(file)) = (self.town.clone(), self.trail.pop()) else { return };
        self.open(&town, file, 0.0);
        (self.follows, self.stale) = (false, true);
        cx.notify();
    }

    fn find(&mut self, node: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.town.as_ref().and_then(|town| town.file.get(node as usize).copied()) else { return };
        self.hits.clear();
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        self.go(file, 0.0, cx);
    }

    fn arrange(&self, size: V2) -> Plan {
        let storeys: Vec<Storey> = self
            .section
            .floors
            .iter()
            .map(|floor| Storey { lines: floor.lines, plain: floor.symbol.is_none() })
            .collect();
        let column = (size.x * 0.2).clamp(120.0, 230.0);
        let house = (size.x * 0.36).clamp(260.0, 520.0);
        let start = ((size.x - house) * 0.5).round();
        let (left, right) = ((14.0, 14.0 + column), (size.x - 14.0 - column, size.x - 14.0));
        let mut spans = floors(&storeys, size.y - MARGIN * 2.0);
        let tall = spans.last().map_or(LOWEST, |span| span.bottom);
        // A low house stands in the middle, a high one starts at the top.
        let top = ((size.y - tall) * 0.5).max(MARGIN);
        for span in &mut spans {
            (span.top, span.bottom) = (span.top + top, span.bottom + top);
        }
        let height = (tall + MARGIN * 2.0).max(size.y);

        let lifts = &self.section.lifts;
        let runs: Vec<(f32, f32)> = lifts.iter().map(|lift| (spans[lift.0].middle(), spans[lift.1].middle())).collect();
        let (lane, count) = lanes(&runs, 5.0);
        let deep = if count == 0 { 0.0 } else { (count as f32 * 8.0 + 10.0).min(house * 0.24) };
        let shaft = start + house - WALL - deep;
        let pipes = lifts
            .iter()
            .enumerate()
            .map(|(ix, (from, to, _))| {
                let lane = lane_at(shaft, start + house - WALL, lane[ix], count);
                (*from, *to, wire(v2(shaft, runs[ix].0 + 3.0), v2(shaft, runs[ix].1 - 3.0), lane))
            })
            .collect();

        let mut plan = Plan {
            size,
            height,
            floors: spans,
            left,
            house: (start, start + house),
            right,
            shaft,
            users: Vec::new(),
            used: Vec::new(),
            wires: Vec::new(),
            pipes,
        };
        let wide = v2(plan.left.1, plan.house.0);
        (plan.users, plan.wires) = tie(&plan, &self.section.users, wide, Spot::User);
        let wide = v2(plan.right.0, plan.house.1);
        let (used, wires) = tie(&plan, &self.section.used, wide, Spot::Used);
        plan.used = used;
        plan.wires.extend(wires);
        plan
    }

    /// Whether a floor or a line belongs to what the pointer is on. None when it is on nothing.
    fn lit(&self, spot: Spot, floor: usize) -> Option<bool> {
        let picked = self.hover.or(self.picked.map(Spot::Floor))?;
        Some(picked == spot || picked == Spot::Floor(floor))
    }

    fn paint(&self, plan: &Plan, p: Palette, offset: V2) -> Vec<([V2; 4], Hsla)> {
        let mut faces = Vec::new();
        let mut quad = |corners: [V2; 4], color: Hsla| faces.push((corners.map(|corner| corner + offset), color));
        let rect = |x: (f32, f32), y: (f32, f32)| [v2(x.0, y.0), v2(x.1, y.0), v2(x.1, y.1), v2(x.0, y.1)];
        let (Some(first), Some(last)) = (plan.floors.first(), plan.floors.last()) else { return faces };
        let (west, east) = plan.house;
        let shell = mix(p.bg, p.line_strong, 0.8);

        for (spot, floor, uses, wire) in &plan.wires {
            let lit = self.lit(*spot, *floor);
            if lit != Some(true) {
                let color = if lit.is_none() { mix(p.line_strong, p.muted, 0.25) } else { p.line };
                run(wire, thick(*uses), color, &mut quad);
            }
        }
        // The side wall and the roof, seen a little from above. The ground is a plain line.
        quad(
            [v2(east, first.top), v2(east, first.top) + DEEP, v2(east, last.bottom) + DEEP, v2(east, last.bottom)],
            shell,
        );
        quad(
            [v2(west, first.top), v2(west, first.top) + DEEP, v2(east, first.top) + DEEP, v2(east, first.top)],
            lit(shell, 1.15),
        );
        quad(rect((plan.left.0, plan.right.1), (last.bottom, last.bottom + 2.0)), p.line_strong);
        quad(rect((west, east), (first.top, last.bottom)), shell);
        for (ix, span) in plan.floors.iter().enumerate() {
            let floor = &self.section.floors[ix];
            let inset = west + WALL + floor.depth as f32 * 14.0;
            let room = (span.top + 1.0, span.bottom - 1.0);
            let Some(symbol) = floor.symbol else {
                quad(rect((west + WALL, east - WALL), room), mix(p.bg, p.line, 0.5));
                continue;
            };
            let kind = self.town.as_ref().map_or("", |town| town.atlas.symbols[symbol as usize].kind.as_str());
            let used = floor.outside + floor.inside > 0;
            let wall = mix(p.raised, kind_color(&p, kind), if used { 0.2 } else { 0.05 });
            let hot = self.hover == Some(Spot::Floor(ix)) || self.picked == Some(ix);
            quad(rect((west + WALL, plan.shaft), room), mix(p.bg, p.line, 0.5));
            quad(rect((inset, plan.shaft), room), if hot { mix(wall, p.text, 0.1) } else { wall });
            quad(rect((inset, inset + 4.0), room), kind_color(&p, kind));
            quad(rect((plan.shaft, east - WALL), room), mix(p.bg, p.raised, 0.6));
            for run in &self.edits {
                let (from, to) = (run.0.max(floor.first), (run.1 + 1).min(floor.last + 1));
                if from >= to || self.section.floor_at(from) != Some(ix) {
                    continue;
                }
                let at = |line: u32| {
                    let lines = (floor.last + 1 - floor.first) as f32;
                    room.0 + (room.1 - room.0) * (line - floor.first) as f32 / lines
                };
                let (top, bottom) = (at(from), at(to).max(at(from) + 3.0).min(room.1));
                let new = self.newest.contains(run);
                quad(rect((inset + 4.0, inset + if new { 14.0 } else { 9.0 }), (top, bottom)), p.leaf);
            }
        }
        for (from, to, pipe) in &plan.pipes {
            let lit = self.lit(Spot::Floor(*from), *to);
            let color = match lit {
                Some(true) => p.lime,
                Some(false) => p.line_strong,
                None => p.muted,
            };
            run(pipe, 1.5, color, &mut quad);
            let end = pipe[3];
            quad(rect((end.x - 1.0, end.x + 5.0), (end.y - 3.0, end.y + 3.0)), color);
        }
        for (spot, floor, uses, wire) in &plan.wires {
            if self.lit(*spot, *floor) == Some(true) {
                run(wire, thick(*uses), p.lime, &mut quad);
            }
        }
        faces
    }

    fn floor(&self, plan: &Plan, ix: usize, offset: V2, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (span, floor) = (plan.floors[ix], &self.section.floors[ix]);
        let town = self.town.as_ref()?;
        let known = &town.atlas.symbols[floor.symbol? as usize];
        let inset = WALL + floor.depth as f32 * 14.0;
        let uses = match (floor.outside, floor.inside) {
            (0, 0) => "no uses".to_owned(),
            (0, _) => "used inside only".to_owned(),
            (1, _) => "1 use".to_owned(),
            (count, _) => format!("{count} uses"),
        };
        let idle = floor.outside + floor.inside == 0;
        let tall = span.height() > 42.0;
        let lines = if floor.first == 0 { "whole file".to_owned() } else { lines(floor.first, floor.last) };
        let dots = (0..floor.outside.min(12)).map(|_| div().size(px(5.)).flex_none().bg(p.text));
        let narrow = plan.shaft - plan.house.0 < 330.0;
        Some(
            v_flex()
                .id(("cutaway-floor", ix))
                .absolute()
                .left(px(plan.house.0 + inset + offset.x))
                .top(px(span.top + offset.y))
                .w(px(plan.shaft - plan.house.0 - inset))
                .h(px(span.height()))
                .pl(px(20.))
                .pr_2()
                .justify_center()
                .overflow_hidden()
                .cursor_pointer()
                .on_hover(cx.listener(move |view, over: &bool, _, cx| view.point(Spot::Floor(ix), *over, cx)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.picked = (view.picked != Some(ix)).then_some(ix);
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(if idle { p.muted } else { p.text })
                        .child(div().flex_1().min_w_0().truncate().child(known.name.clone()))
                        .when(!narrow, |row| row.child(h_flex().gap(px(2.)).children(dots)))
                        .child(div().flex_none().text_xs().text_color(p.muted).child(uses)),
                )
                .when(tall, |room| {
                    room.child(div().text_xs().text_color(p.muted).truncate().child(format!("{}, {lines}", known.kind)))
                })
                .into_any_element(),
        )
    }

    fn point(&mut self, spot: Spot, over: bool, cx: &mut Context<Self>) {
        if over {
            self.hover = Some(spot);
        } else if self.hover == Some(spot) {
            self.hover = None;
        }
        cx.notify();
    }

    fn neighbour(&self, plan: &Plan, spot: Spot, offset: V2, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (list, places, column, ix, from) = match spot {
            Spot::User(ix) => (&self.section.users, &plan.users, plan.left, ix, -1.0),
            Spot::Used(ix) => (&self.section.used, &plan.used, plan.right, ix, 1.0),
            Spot::Floor(_) => return None,
        };
        let (neighbour, middle) = (list.get(ix)?, *places.get(ix)?);
        let town = self.town.as_ref()?;
        let file = neighbour.file;
        let path = &town.atlas.files[file as usize].path;
        let lit = match self.hover.or(self.picked.map(Spot::Floor)) {
            None => true,
            Some(Spot::Floor(floor)) => neighbour.ties.iter().any(|tie| tie.0 == floor),
            Some(other) => other == spot,
        };
        let folder = path.rsplit_once('/').map_or("", |split| split.0);
        let color = mix(p.raised, group_color(&p, folder), if lit { 0.45 } else { 0.15 });
        let tip: SharedString = path.clone().into();
        Some(
            h_flex()
                .id(SharedString::from(format!("cutaway-file-{from}-{file}")))
                .absolute()
                .left(px(column.0 + offset.x))
                .top(px(middle - BLOCK * 0.5 + offset.y))
                .w(px(column.1 - column.0))
                .h(px(BLOCK))
                .px_2()
                .gap_2()
                .bg(color)
                .border_1()
                .border_color(if self.hover == Some(spot) { p.text } else { p.line_strong })
                .text_xs()
                .text_color(if lit { p.text } else { p.muted })
                .cursor_pointer()
                .on_hover(cx.listener(move |view, over: &bool, _, cx| view.point(spot, *over, cx)))
                .on_click(cx.listener(move |view, _, _, cx| view.go(file, from, cx)))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                .child(div().flex_1().min_w_0().truncate().child(words::file_name(path)))
                .child(div().flex_none().text_color(p.muted).child(neighbour.uses().to_string()))
                .into_any_element(),
        )
    }

    fn header(&self, town: &Town, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let path = self.file.map(|file| town.atlas.files[file as usize].path.clone()).unwrap_or_default();
        let moment = self.kit.state.read(cx).moment();
        let visit = self.visit.as_ref().map(|visit| {
            let vague = if visit.edit && self.vague { ". The tool did not say which lines" } else { "" };
            let color = if visit.edit { p.leaf } else { p.sky };
            parts::legend(p, color, format!("{}, {} ago{vague}", visit.text, words::duration(moment - visit.at)))
        });
        v_flex()
            .flex_none()
            .px_3()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("cutaway-back")
                            .ghost()
                            .small()
                            .icon(Icon::empty().path("icons/arrow-left.svg"))
                            .tooltip("Back to the file before")
                            .disabled(self.trail.is_empty())
                            .on_click(cx.listener(|view, _, _, cx| view.back(cx))),
                    )
                    .child(div().flex_1().min_w_0().truncate().font_medium().child(path))
                    .child(
                        Button::new("cutaway-follow")
                            .small()
                            .label("Follow the agents")
                            .selected(self.follows)
                            .tooltip("Always open the file an agent touched last")
                            .on_click(cx.listener(|view, _, _, cx| {
                                (view.follows, view.stale) = (!view.follows, true);
                                cx.notify();
                            })),
                    )
                    .child(div().w(px(210.)).child(Input::new(&self.input).small())),
            )
            .child(
                h_flex()
                    .gap_3()
                    .text_sm()
                    .child(div().flex_1().min_w_0().child(self.sentence.clone()))
                    .children(visit.map(|visit| visit.flex_none())),
            )
    }

    fn results(&self, town: &Town, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let rows: Vec<_> = self
            .hits
            .iter()
            .map(|node| {
                let node = *node;
                let known = &town.graph.nodes[node as usize];
                div()
                    .id(("cutaway-hit", node as usize))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|row| row.bg(p.lifted))
                    .child(div().text_sm().truncate().child(known.name.clone()))
                    .child(div().text_xs().text_color(p.muted).truncate().child(known.path.clone()))
                    .on_click(cx.listener(move |view, _, window, cx| view.find(node, window, cx)))
            })
            .collect();
        (!rows.is_empty())
            .then(|| parts::card(p).absolute().top_1().right_3().w(px(300.)).p_1().gap_0p5().occlude().children(rows))
    }

    /// Everything about the floor the user clicked.
    fn details(&self, town: &Town, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let floor = self.section.floors.get(self.picked?)?;
        let symbol = &town.atlas.symbols[floor.symbol? as usize];
        let place = format!("{}:{}", town.atlas.files[self.file? as usize].path, floor.first.max(1));
        let (copy, ask) = (place.clone(), place.clone());
        let uses = format!("{} from other files, {} from inside this file", floor.outside, floor.inside);
        let signature = symbol.signature.clone().filter(|text| !text.trim().is_empty());
        Some(
            parts::card(p)
                .absolute()
                .bottom_3()
                .left_3()
                .w(px(380.))
                .occlude()
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().font_medium().child(symbol.name.clone()))
                        .child(
                            Button::new("cutaway-close")
                                .ghost()
                                .xsmall()
                                .icon(Icon::empty().path("icons/x.svg"))
                                .tooltip("Close")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.picked = None;
                                    cx.notify();
                                })),
                        ),
                )
                .children(signature.map(|text| div().text_xs().text_color(p.muted).truncate().child(text)))
                .child(div().text_xs().text_color(p.muted).child(format!("{}, {uses}", symbol.kind)))
                .child(div().text_xs().truncate().child(place))
                .child(
                    h_flex()
                        .gap_2()
                        .child(Button::new("cutaway-ask").small().label("Ask about it").on_click(cx.listener(
                            move |view, _, _, cx| {
                                view.kit.state.update(cx, |state, cx| state.ask(&ask, cx));
                            },
                        )))
                        .child(Button::new("cutaway-copy").ghost().small().label("Copy place").on_click(cx.listener(
                            move |view, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                view.kit.state.update(cx, |state, cx| state.notice("Copied the place.", cx));
                            },
                        ))),
                ),
        )
    }

    fn legend(&self, town: &Town, p: Palette) -> impl IntoElement + use<> {
        let mut kinds: Vec<&str> = Vec::new();
        for floor in &self.section.floors {
            let Some(symbol) = floor.symbol else { continue };
            let kind = town.atlas.symbols[symbol as usize].kind.as_str();
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        let kinds = kinds.into_iter().map(|kind| parts::legend(p, kind_color(&p, kind), kind.to_owned()));
        h_flex()
            .flex_none()
            .flex_wrap()
            .px_3()
            .py_2()
            .gap_x_4()
            .gap_y_1()
            .border_t_1()
            .border_color(p.line)
            .children(kinds)
            .when(self.section.floors.iter().any(|floor| floor.symbol.is_none()), |row| {
                row.child(parts::legend(p, p.line, "between symbols"))
            })
            .when(!self.edits.is_empty(), |row| row.child(parts::legend(p, p.leaf, "edited lines, newest wide")))
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child("Line 1 is at the top. Pipes on the right wall join floors that use each other."),
            )
    }
}

impl Render for Cutaway {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let load = self.kit.library.update(cx, |library, cx| library.town(cx));
        if let Some(instead) = parts::town_message(p, &load, &self.kit.library) {
            self.town = None;
            return instead;
        }
        let Some(town) = load.ready().cloned() else { return div().into_any_element() };
        if self.town.as_ref().is_none_or(|known| !Rc::ptr_eq(known, &town)) {
            (self.town, self.file, self.stale) = (Some(town.clone()), None, true);
            self.trail.clear();
        }
        if std::mem::take(&mut self.stale) {
            self.sync()(self, cx);
        }
        if self.file.is_none() {
            // Nobody touched a file yet: start with the one most others use.
            let most = town.graph.nodes.iter().enumerate().max_by_key(|(_, node)| node.degree_in);
            if let Some(file) = most.and_then(|(node, _)| town.file.get(node).copied()) {
                self.open(&town, file, 0.0);
            }
        }
        let dt = self.eye.tick();
        let size = self.eye.size();
        if !Settings::get(cx).effects.motion {
            self.slide.snap(0.0);
        } else if self.slide.step(dt, 14.0) && window.is_window_active() {
            window.request_animation_frame();
        }
        if self.eye.placed() && self.plan.as_ref().is_none_or(|plan| plan.size != size) {
            self.plan = Some(Rc::new(self.arrange(size)));
        }
        let mut body = div().id("cutaway-body").relative().flex_1().min_h_0().overflow_hidden();
        let mut faces = Vec::new();
        if let Some(plan) = self.plan.clone() {
            self.scroll = self.scroll.clamp(0.0, plan.height - plan.size.y);
            let offset = v2(self.slide.value, -self.scroll);
            faces = self.paint(&plan, p, offset);
            let seen = |middle: f32, half: f32| {
                middle + half > self.scroll - 10.0 && middle - half < self.scroll + size.y + 10.0
            };
            let mut things: Vec<AnyElement> = Vec::new();
            for (ix, span) in plan.floors.iter().enumerate() {
                if seen(span.middle(), span.height()) {
                    things.extend(self.floor(&plan, ix, offset, p, cx));
                }
            }
            for (ix, middle) in plan.users.iter().enumerate().filter(|(_, middle)| seen(**middle, PITCH)) {
                let _ = middle;
                things.extend(self.neighbour(&plan, Spot::User(ix), offset, p, cx));
            }
            for (ix, middle) in plan.used.iter().enumerate().filter(|(_, middle)| seen(**middle, PITCH)) {
                let _ = middle;
                things.extend(self.neighbour(&plan, Spot::Used(ix), offset, p, cx));
            }
            let head = |column: (f32, f32), all: usize, shown: usize, name: &str| {
                let text = match (all, all - shown) {
                    (0, _) => format!("No file {name}"),
                    (all, 0) => format!("{all} {}", if all == 1 { name.to_owned() } else { plural(name) }),
                    (all, _) => format!("{shown} of {all} {}", plural(name)),
                };
                let wide = column.1 - column.0;
                div()
                    .absolute()
                    .left(px(column.0))
                    .top(px(8.0 - self.scroll))
                    .w(px(wide))
                    .text_xs()
                    .text_color(p.muted)
                    .truncate()
                    .child(text)
            };
            let (users, used) = (&self.section.users, &self.section.used);
            things.push(head(plan.left, users.len(), plan.users.len(), "uses it").into_any_element());
            things.push(head(plan.right, used.len(), plan.used.len(), "is used by it").into_any_element());
            body = body.children(things);
        }
        let canvas = self.eye.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            faces.into_iter().for_each(|(corners, color)| shapes.face(corners, color));
            shapes.paint(window);
        });
        let inner = body
            .on_scroll_wheel(cx.listener(|view, event: &ScrollEvent, _, cx| {
                view.scroll -= f32::from(event.delta.pixel_delta(px(20.)).y);
                cx.notify();
            }))
            .children(self.results(&town, p, cx))
            .children(self.details(&town, p, cx));
        v_flex()
            .id("cutaway")
            .size_full()
            .child(self.header(&town, p, cx))
            .child(inner)
            .child(self.legend(&town, p))
            .into_any_element()
    }
}

/// Stands the neighbours of one side next to the floors they are tied to, and lays the lines.
/// `wide` runs from the neighbours to the wall.
fn tie(
    plan: &Plan,
    neighbours: &[Neighbour],
    wide: V2,
    spot: fn(usize) -> Spot,
) -> (Vec<f32>, Vec<(Spot, usize, u32, [V2; 4])>) {
    let room = ((plan.height - MARGIN) / PITCH) as usize;
    let neighbours = &neighbours[..neighbours.len().min(room)];
    let main = |ix: usize| plan.floors[neighbours[ix].ties[0].0].middle();
    let mut order: Vec<usize> = (0..neighbours.len()).collect();
    order.sort_by(|a, b| main(*a).total_cmp(&main(*b)));
    let wanted: Vec<f32> = order.iter().map(|ix| main(*ix)).collect();
    let mut places = vec![0.0; neighbours.len()];
    for (at, ix) in spread(&wanted, PITCH, (MARGIN * 0.7, plan.height - 6.0)).into_iter().zip(&order) {
        places[*ix] = at;
    }
    // Lines come into a floor at different heights, sorted like the files they come from.
    let mut ties: Vec<(usize, usize, u32)> = Vec::new();
    for ix in order {
        ties.extend(neighbours[ix].ties.iter().map(|(floor, uses)| (*floor, ix, *uses)));
    }
    ties.sort_by(|a, b| a.0.cmp(&b.0).then(places[a.1].total_cmp(&places[b.1])));
    let runs: Vec<(f32, f32)> = ties
        .iter()
        .enumerate()
        .map(|(at, (floor, ix, _))| {
            let first = ties.partition_point(|tie| tie.0 < *floor);
            let count = ties.partition_point(|tie| tie.0 <= *floor) - first;
            let span = plan.floors[*floor];
            (places[*ix], span.top + span.height() * (at - first + 1) as f32 / (count + 1) as f32)
        })
        .collect();
    let (lane, count) = lanes(&runs, 3.0);
    let wires = ties
        .iter()
        .enumerate()
        .map(|(at, (floor, ix, uses))| {
            let (from, to) = (v2(wide.x, runs[at].0), v2(wide.y, runs[at].1));
            (spot(*ix), *floor, *uses, wire(from, to, lane_at(wide.y, wide.x, lane[at], count)))
        })
        .collect();
    (places, wires)
}

/// A bent line as three flat bars.
fn run(points: &[V2; 4], width: f32, color: Hsla, quad: &mut impl FnMut([V2; 4], Hsla)) {
    let half = width * 0.5;
    for pair in points.windows(2) {
        let low = v2(pair[0].x.min(pair[1].x) - half, pair[0].y.min(pair[1].y) - half);
        let high = v2(pair[0].x.max(pair[1].x) + half, pair[0].y.max(pair[1].y) + half);
        quad([low, v2(high.x, low.y), high, v2(low.x, high.y)], color);
    }
}

fn thick(uses: u32) -> f32 {
    1.0 + (uses.min(7) - 1) as f32 * 0.5
}

fn lines(first: u32, last: u32) -> String {
    if first == last { format!("line {first}") } else { format!("lines {first} to {last}") }
}

/// "uses it" for one file, "use it" for several.
fn plural(one: &str) -> String {
    format!(
        "files {}",
        if one.starts_with("is ") { one.replacen("is ", "are ", 1) } else { one.replacen("uses", "use", 1) }
    )
}

fn kind_color(p: &Palette, kind: &str) -> Hsla {
    match kind {
        "function" => p.sky,
        "method" => p.sky_light,
        "class" => p.violet,
        "type" | "interface" | "enum" => p.amber,
        "endpoint" => p.coral,
        _ => p.moss,
    }
}

/// The colour the code map gives a folder.
fn group_color(p: &Palette, folder: &str) -> Hsla {
    let hues = [p.leaf, p.sky, p.violet, p.amber, p.bark, p.moss, p.accent, p.coral];
    let pick = Rng::from_text(folder).unit() * hues.len() as f32;
    mix(hues[pick as usize % hues.len()], p.line_strong, 0.62)
}
