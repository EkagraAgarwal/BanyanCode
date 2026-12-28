//! The code city growing through the git history. Every file that ever existed has one lot, so nothing jumps.

use std::cell::Cell;
use std::rc::Rc;

use banyan_client::lab::history::History;
use banyan_client::lab::timelapse::{Growth, date};
use banyan_scene::Camera;
use banyan_scene::lab::timelapse::{Plan, Rise, height};
use banyan_scene::math::{Rng, V2, v2, v3};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, FocusHandle, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollEvent, SharedString, Subscription, Task, Window, canvas, div, fill, point, px,
    size,
};

use super::eye::{Eye, PITCH, YAW};
use super::library::Load;
use super::{Kit, LabView, parts};
use crate::paint::{Shapes, lit, mix};
use crate::settings::Settings;
use crate::state::Signal;
use crate::theme::Palette;
use crate::views::map::city::{self, City, Shape};

pub const VIEW: LabView = LabView {
    id: "timelapse",
    name: "City through time",
    about: "The code city growing commit by commit from the git history. Shows where the work went, who did it, and what was torn down.",
    icon: "icons/history.svg",
    open: |kit, window, cx| cx.new(|cx| Timelapse::new(kit, window, cx)).into(),
};

/// Seconds the whole history takes at normal speed.
const LENGTH: f32 = 60.0;
const SPEEDS: [(&str, f32); 4] = [("0.5x", 0.5), ("1x", 1.0), ("2x", 2.0), ("4x", 4.0)];
/// Authors with a colour of their own.
const NAMED: usize = 5;
const STRIP: f32 = 44.0;

struct Timelapse {
    kit: Kit,
    focus: FocusHandle,
    eye: Eye,
    story: Option<Rc<Story>>,
    /// The history the story is made of, or is being made of.
    source: Option<Rc<History>>,
    task: Option<Task<()>>,
    fitted: bool,
    /// The commit shown, and the last one there is at the moment looked at.
    commit: usize,
    limit: usize,
    /// Where playing is, in commits.
    position: f32,
    playing: bool,
    speed: usize,
    rise: Rise,
    /// What the picture was drawn for.
    drawn: Option<([f32; 8], f32, Option<u32>, Palette)>,
    picture: Rc<Vec<Shape>>,
    blocks: Vec<Block>,
    labels: Vec<Label>,
    hover: Option<(u32, V2)>,
    selected: Option<u32>,
    strip: Rc<Cell<Bounds<Pixels>>>,
    scrubbing: bool,
    week: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

struct Story {
    history: Rc<History>,
    growth: Growth,
    plan: Plan,
    /// The commit that brought the first file of each folder.
    founded: Vec<u32>,
}

struct Block {
    lot: u32,
    foot: V2,
    roof: V2,
    half: f32,
}

struct Label {
    at: V2,
    text: SharedString,
    strong: bool,
}

impl Timelapse {
    fn new(kit: Kit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&kit.library, |_, _, cx| cx.notify()),
            cx.subscribe(&kit.state, |this, _, signal, cx| {
                if matches!(signal, Signal::Playhead) {
                    this.follow(cx);
                }
            }),
            cx.observe_global_in::<Settings>(window, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            kit,
            focus,
            eye: Eye::new(YAW, PITCH),
            story: None,
            source: None,
            task: None,
            fitted: false,
            commit: 0,
            limit: 0,
            position: 0.0,
            playing: false,
            speed: 1,
            rise: Rise::default(),
            drawn: None,
            picture: Rc::default(),
            blocks: Vec::new(),
            labels: Vec::new(),
            hover: None,
            selected: None,
            strip: Rc::default(),
            scrubbing: false,
            week: None,
            _subscriptions: subscriptions,
        }
    }

    fn arrange(&mut self, history: &Rc<History>, cx: &mut Context<Self>) {
        if self.source.as_ref().is_some_and(|known| Rc::ptr_eq(known, history)) {
            return;
        }
        (self.source, self.story) = (Some(history.clone()), None);
        let (history, copy) = (history.clone(), (**history).clone());
        self.task = Some(cx.spawn(async move |this, cx| {
            let made = cx.background_executor().spawn(async move {
                let growth = Growth::new(&copy);
                let plan = Plan::new(growth.lots.iter().map(|lot| lot.path.clone()));
                let mut founded = vec![u32::MAX; plan.plates.len()];
                for (lot, place) in growth.lots.iter().zip(&plan.lots) {
                    let first = lot.steps.first().map_or(u32::MAX, |step| step.commit);
                    let plate = &mut founded[place.plate as usize];
                    *plate = first.min(*plate);
                }
                (growth, plan, founded)
            });
            let (growth, plan, founded) = made.await;
            this.update(cx, |this, cx| {
                (this.fitted, this.selected, this.hover, this.playing) = (false, None, None, false);
                this.drawn = None;
                this.story = Some(Rc::new(Story { history, growth, plan, founded }));
                this.commit = this.limit;
                this.follow(cx);
                this.rise.now.clone_from(&this.rise.goal);
            })
            .ok();
        }));
    }

    /// Nothing newer than the moment looked at may show, so the time machine moves the end of the film.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(story) = self.story.clone() else { return };
        let at_end = self.commit >= self.limit;
        self.limit = match self.kit.state.read(cx).playhead {
            Some(moment) => story.growth.commit_at(moment),
            None => story.growth.moments.len().saturating_sub(1),
        };
        let to = if at_end { self.limit } else { self.commit };
        self.go(to, cx);
    }

    fn go(&mut self, commit: usize, cx: &mut Context<Self>) {
        self.playing = false;
        self.show(commit.min(self.limit));
        self.position = self.commit as f32;
        cx.notify();
    }

    fn show(&mut self, commit: usize) {
        let Some(story) = &self.story else { return };
        self.commit = commit;
        let growth = &story.growth;
        let goal = |lot: &banyan_client::lab::timelapse::Lot| {
            lot.at(commit).filter(|step| step.alive).map_or(0.0, |step| height(step.lines, growth.long))
        };
        self.rise.goal = growth.lots.iter().map(goal).collect();
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        if !Settings::get(cx).effects.motion {
            return;
        }
        let start = !self.playing;
        if start && self.commit >= self.limit {
            self.go(0, cx);
        }
        self.playing = start;
        cx.notify();
    }

    fn step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let effects = Settings::get(cx).effects;
        let Some(story) = self.story.clone() else { return };
        let passed = self.eye.tick();
        if !effects.three_d {
            self.eye.camera.yaw.target = YAW;
            self.eye.camera.pitch.target = PITCH;
        }
        if !self.eye.placed() {
            return;
        }
        let first = !std::mem::replace(&mut self.fitted, true);
        if first {
            self.fit();
        }
        self.playing &= effects.motion;
        if self.playing {
            let rate = (story.growth.moments.len() as f32 / LENGTH).max(2.0) * SPEEDS[self.speed].1;
            self.position = (self.position + rate * passed).min(self.limit as f32);
            if self.position as usize != self.commit {
                self.show(self.position as usize);
            }
            self.playing = self.commit < self.limit;
        }
        let mut moving = self.eye.camera.step(if first || !effects.motion { 10.0 } else { passed });
        moving |= self.rise.step(if effects.motion { passed } else { 10.0 });
        // Pointing at things renders too, and then a city of thousands can stay as it is.
        let p = Palette::of(cx);
        let look = (look(&self.eye.camera), self.position, self.selected, p);
        if self.drawn.replace(look) != Some(look) || moving {
            self.draw(&story, p);
        }
        if moving || self.playing {
            // The next picture differs even when only the buildings move.
            self.drawn = None;
            eprintln!("DBG");
            window.request_animation_frame();
        }
    }

    fn fit(&mut self) {
        let Some(story) = &self.story else { return };
        let corners = story.plan.plates.iter().flat_map(|plate| {
            let (at, r) = (plate.at, plate.radius);
            [(-r, -r), (r, -r), (r, r), (-r, r)].map(|(x, y)| v3(at.x + x, 0.0, at.y + y))
        });
        self.eye.camera.fit(corners, 48.0);
    }

    fn draw(&mut self, story: &Story, p: Palette) {
        let camera = &self.eye.camera;
        let (zoom, view) = (camera.zoom.value, camera.viewport);
        let mut city = City::new(camera);
        let light = Light::new(&city, camera.yaw.value);
        let depth = |at: V2| camera.depth(v3(at.x, 0.0, at.y));
        let seen =
            |at: V2, reach: f32| at.x > -reach && at.y > -reach && at.x < view.x + reach && at.y < view.y + reach;

        let mut plates: Vec<_> = story.plan.plates.iter().zip(&story.founded).collect();
        plates.retain(|(_, founded)| **founded as usize <= self.commit);
        plates.sort_by(|(a, _), (b, _)| a.depth.cmp(&b.depth).then(depth(b.at).total_cmp(&depth(a.at))));
        for (plate, _) in &plates {
            if seen(city.at(plate.at, 0.0), plate.radius * zoom) {
                let color = mix(p.bg, tint(&p, &plate.path), 0.16);
                if plate.radius * zoom > 40.0 {
                    city.plate(plate.at, plate.radius, (plate.radius * 0.08).min(9.0 / zoom), color);
                } else {
                    octagon(&mut city, plate.at, plate.radius, color);
                }
            }
        }

        let fade = fade(story.growth.moments.len());
        let mut lots: Vec<(f32, u32)> = Vec::with_capacity(story.plan.lots.len());
        for (ix, (lot, place)) in story.growth.lots.iter().zip(&story.plan.lots).enumerate() {
            let known = lot.steps.first().is_some_and(|step| step.commit as usize <= self.commit);
            if known && seen(city.at(place.at, 0.0), 120.0 + zoom) {
                lots.push((depth(place.at), ix as u32));
            }
        }
        lots.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, ix) in &lots {
            let place = story.plan.lots[*ix as usize];
            if self.rise.goal[*ix as usize] == 0.0 && place.half * zoom > 1.5 {
                city.outline(place.at, place.half, 1.0, p.line_strong);
            }
            if self.selected == Some(*ix) {
                city.outline(place.at, place.half + 4.0 / zoom, 2.0, p.text);
            }
        }
        self.blocks.clear();
        for (_, ix) in lots {
            let (place, tall) = (story.plan.lots[ix as usize], self.rise.now[ix as usize]);
            if tall > 0.0
                && let Some(step) = story.growth.lots[ix as usize].at(self.commit)
            {
                let age = (self.position - step.commit as f32).max(0.0) / fade;
                let base = mix(tint(&p, &story.plan.plates[place.plate as usize].path), p.line_strong, 0.6);
                let color = mix(author_color(&p, step.author), base, age.min(1.0));
                let color = if self.selected == Some(ix) { p.text } else { color };
                light.building(&mut city, place.at, place.half, tall, zoom, color);
            }
            let (foot, roof) = (city.at(place.at, 0.0), city.at(place.at, tall));
            self.blocks.push(Block { lot: ix, foot, roof, half: place.half * zoom });
        }

        let mut names = Names { view, taken: Vec::new(), labels: Vec::new() };
        let above = |block: &Block| block.roof - v2(0.0, block.half * 0.7 + 10.0);
        let changed = story.growth.moments.get(self.commit).map_or(&[][..], |moment| &moment.changed);
        let named = self.blocks.iter().rev().filter(|block| Some(block.lot) == self.selected);
        let named = named.chain(self.blocks.iter().rev().filter(|block| changed.contains(&block.lot)).take(4));
        for block in named {
            let path = story.growth.lots[block.lot as usize].name(self.commit);
            names.place(above(block), crate::words::file_name(path), true);
        }
        let centre = view * 0.5;
        let near = camera.ground(centre + v2(0.0, 1.0)) - camera.ground(centre);
        let near = v2(near.x, near.z).normalized();
        plates.sort_by(|(a, _), (b, _)| b.radius.total_cmp(&a.radius));
        for (plate, _) in plates.iter().filter(|(plate, _)| plate.radius * zoom > 12.0) {
            let at = city.at(plate.at + near * plate.radius, 0.0) + v2(0.0, 12.0);
            names.place(at, short_folder(&plate.path), false);
        }
        self.labels = names.labels;
        self.picture = Rc::new(city.shapes);
    }

    fn pick(&self, at: V2) -> Option<u32> {
        let on = |block: &&Block| {
            let slack = block.half * 0.7;
            (at.x - block.foot.x).abs() <= block.half * 1.3
                && at.y >= block.roof.y - slack
                && at.y <= block.foot.y + slack
        };
        self.blocks.iter().rev().find(on).map(|block| block.lot)
    }

    /// Where along the strip the pointer is, 0 to 1.
    fn along(&self, at: Point<Pixels>) -> f64 {
        let strip = self.strip.get();
        f64::from(((at.x - strip.origin.x) / strip.size.width.max(px(1.0))).clamp(0.0, 1.0))
    }

    fn scrub(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(story) = self.story.clone() else { return };
        let (first, span) = span(&story.growth);
        self.go(story.growth.commit_at(first + span * self.along(at)), cx);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.scrubbing {
            return self.scrub(event.position, cx);
        }
        let turns = Settings::get(cx).effects.three_d && event.pressed_button == Some(MouseButton::Right);
        if self.eye.moved(event, turns) {
            self.hover = None;
            return cx.notify();
        }
        let at = self.eye.local(event.position);
        let hover = self.pick(at).map(|lot| (lot, at));
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.scrubbing = false;
        if let Some(at) = self.eye.up(event)
            && event.button == MouseButton::Left
        {
            self.selected = self.pick(at);
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let by = if event.keystroke.modifiers.shift { 10 } else { 1 };
        match event.keystroke.key.as_str() {
            "left" => self.go(self.commit.saturating_sub(by), cx),
            "right" => self.go(self.commit + by, cx),
            "home" => self.go(0, cx),
            "end" => self.go(self.limit, cx),
            "space" => self.play(cx),
            "escape" => {
                self.selected = None;
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn dock(&self, story: &Rc<Story>, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(commit) = story.history.commits.get(self.commit) else { return div() };
        let motion = Settings::get(cx).effects.motion;
        let icon = |id: &'static str, path: &'static str, tip: &'static str| {
            Button::new(id).ghost().small().icon(Icon::empty().path(path)).tooltip(tip)
        };
        let (path, tip) = match (motion, self.playing) {
            (false, _) => ("icons/play.svg", "Playing is off while motion is reduced. Drag the strip instead."),
            (_, true) => ("icons/pause.svg", "Pause (space)"),
            (_, false) => ("icons/play.svg", "Play (space)"),
        };
        let author = story.growth.authors.iter().position(|(name, _)| *name == commit.author).unwrap_or(NAMED);
        let row = h_flex()
            .gap_1()
            .child(
                icon("timelapse-back", "icons/step-back.svg", "One commit back (left arrow)")
                    .on_click(cx.listener(|this, _, _, cx| this.go(this.commit.saturating_sub(1), cx))),
            )
            .child(
                icon("timelapse-play", path, tip)
                    .disabled(!motion)
                    .on_click(cx.listener(|this, _, _, cx| this.play(cx))),
            )
            .child(
                icon("timelapse-next", "icons/step-forward.svg", "One commit on (right arrow)")
                    .on_click(cx.listener(|this, _, _, cx| this.go(this.commit + 1, cx))),
            )
            .child(
                Button::new("timelapse-speed")
                    .ghost()
                    .small()
                    .label(SPEEDS[self.speed].0)
                    .tooltip("Change how fast it plays")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.speed = (this.speed + 1) % SPEEDS.len();
                        cx.notify();
                    })),
            )
            .child(div().w(px(92.)).flex_none().pl_1().text_sm().font_semibold().child(date(commit.at)))
            .child(div().size(px(9.)).flex_none().rounded(px(2.)).bg(author_color(&p, author as u32)))
            .child(div().max_w(px(160.)).mr_2().flex_none().truncate().text_sm().child(commit.author.clone()))
            .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.muted).child(commit.subject.clone()))
            .child(div().flex_none().text_xs().text_color(p.muted).child(format!(
                "{} of {}",
                grouped(self.commit as u64 + 1),
                grouped(story.growth.moments.len() as u64)
            )));
        let caption = match self.week.and_then(|ix| story.growth.weeks.get(ix)) {
            Some(week) => format!(
                "Week of {}: {} lines added, {} removed",
                date(week.from),
                grouped(week.added.into()),
                grouped(week.removed.into())
            ),
            // The library reads no more than this, so older files are unknown until they change.
            None if story.history.commits.len() >= 5_000 => {
                "Lines added and removed per week. Only the newest 5,000 commits: an older file appears at its first change in them.".into()
            }
            None => "Lines per week: added above, removed below. Bars grow with the square root.".into(),
        };
        v_flex()
            .flex_none()
            .px_3()
            .pt_2()
            .pb_2()
            .gap_1()
            .border_t_1()
            .border_color(p.line)
            .child(row)
            .child(self.strip(story, p, cx))
            .child(div().text_xs().text_color(p.faint).truncate().child(caption))
    }

    fn strip(&self, story: &Rc<Story>, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (known, story, commit, limit) = (self.strip.clone(), story.clone(), self.commit, self.limit);
        div()
            .id("timelapse-strip")
            .h(px(STRIP))
            .w_full()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.scrubbing = true;
                    this.scrub(event.position, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let weeks = this.story.as_ref().map_or(0, |story| story.growth.weeks.len());
                let week = Some(((this.along(event.position) * weeks as f64) as usize).min(weeks.saturating_sub(1)));
                if week != this.week {
                    this.week = week;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside {
                    this.week = None;
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |bounds, _, _| known.set(bounds),
                    move |bounds, _, window, _| paint_strip(bounds, &story.growth, commit, limit, p, window),
                )
                .size_full(),
            )
    }

    fn facts(&self, story: &Story, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let growth = &story.growth;
        let moment = growth.moments.get(self.commit)?;
        let busiest = moment.busiest.map(|(folder, count)| {
            let name = &growth.folders[folder as usize];
            let name = if name.is_empty() { "top folder" } else { name };
            (name.to_owned(), format!("{} file changes in 30 days", grouped(count.into())))
        });
        let oldest = moment.oldest.and_then(|ix| {
            let lot = &growth.lots[ix as usize];
            let since = growth.moments[lot.at(self.commit)?.commit as usize].at;
            Some((ix, lot.name(self.commit).to_owned(), format!("not changed since {}", date(since))))
        });
        let block = |title: &'static str, name: String, more: String| {
            v_flex()
                .child(div().text_color(p.muted).child(title))
                .child(div().truncate().font_medium().child(name))
                .child(div().text_xs().text_color(p.muted).child(more))
        };
        Some(
            parts::card(p)
                .child(parts::fact(p, "Files", grouped(moment.files.into())))
                .child(parts::fact(p, "Lines", grouped(moment.lines)))
                .children(busiest.map(|(name, more)| block("Busiest folder", name, more)))
                .children(oldest.map(|(ix, path, more)| {
                    block("Longest untouched file", crate::words::file_name(&path), more)
                        .id("timelapse-oldest")
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|row| row.bg(p.lifted))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = Some(ix);
                            cx.notify();
                        }))
                })),
        )
    }

    fn picked(&self, story: &Story, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let lot = &story.growth.lots[self.selected? as usize];
        let (path, first) = (lot.name(self.commit).to_owned(), lot.steps.first()?);
        let on = |commit: u32| date(story.growth.moments[commit as usize].at);
        let by = |author: u32| story.growth.authors.get(author as usize).map_or("", |(name, _)| name.as_str());
        let state = match lot.at(self.commit) {
            None => format!("Not there yet. Added on {}.", on(first.commit)),
            Some(step) if !step.alive => format!("Gone since {}.", on(step.commit)),
            Some(step) => {
                let times = lot.steps.partition_point(|step| step.commit as usize <= self.commit);
                format!(
                    "{} lines. Added on {}, changed in {times} commits, last on {} by {}.",
                    grouped(step.lines.into()),
                    on(first.commit),
                    on(step.commit),
                    by(step.author)
                )
            }
        };
        let today = lot.steps.last().is_some_and(|step| step.alive).then(|| lot.path.clone());
        Some(
            parts::card(p)
                .child(div().font_semibold().truncate().child(crate::words::file_name(&path)))
                .child(div().text_xs().text_color(p.faint).child(path))
                .child(div().text_color(p.muted).child(state))
                .children(today.map(|path| {
                    h_flex().child(Button::new("timelapse-ask").small().label("Ask about this file").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.kit.state.update(cx, |state, cx| state.ask(&path, cx));
                        }),
                    ))
                })),
        )
    }

    fn legend(&self, story: &Story, p: Palette) -> impl IntoElement + use<> {
        let authors = &story.growth.authors;
        let named = authors.iter().take(NAMED).enumerate();
        parts::card(p)
            .gap_1()
            .child(div().text_xs().font_semibold().child("Just changed by"))
            .children(named.map(|(ix, (name, _))| parts::legend(p, author_color(&p, ix as u32), name.clone())))
            .when(authors.len() > NAMED, |card| {
                card.child(parts::legend(
                    p,
                    author_color(&p, NAMED as u32),
                    format!("{} others", authors.len() - NAMED),
                ))
            })
            .child(div().pt_1().text_xs().text_color(p.muted).child("Height is the number of lines."))
            .child(div().text_xs().text_color(p.muted).child("An empty square was a file once."))
    }

    fn scene(&self, story: &Rc<Story>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let picture = self.picture.clone();
        let canvas = self.eye.canvas(cx.entity(), move |origin, window, _| {
            let mut shapes = Shapes::new(origin, p);
            city::paint(&picture, &mut shapes);
            shapes.paint(window);
        });
        let names = self.labels.iter().map(|label| {
            let wide = width(&label.text) + 24.0;
            let row = h_flex().justify_center().text_xs().whitespace_nowrap();
            let row = if label.strong {
                row.child(div().px_1().rounded(px(4.)).bg(p.lifted).child(label.text.clone()))
            } else {
                row.font_semibold().text_color(p.muted).child(label.text.clone())
            };
            div().absolute().left(px(label.at.x - wide * 0.5)).top(px(label.at.y - 9.0)).w(px(wide)).child(row)
        });
        let size = self.eye.size();
        let tip = self.hover.map(|(lot, at)| {
            let lot = &story.growth.lots[lot as usize];
            let state = match lot.at(self.commit) {
                Some(step) if step.alive => format!("{} lines", grouped(step.lines.into())),
                _ => "deleted".into(),
            };
            div()
                .absolute()
                .left(px((at.x + 14.0).min((size.x - 260.0).max(0.0))))
                .top(px((at.y + 16.0).min((size.y - 30.0).max(0.0))))
                .px_2()
                .py_1()
                .rounded(px(6.))
                .border_1()
                .border_color(p.line_strong)
                .bg(p.lifted)
                .text_xs()
                .child(format!("{}, {state}", crate::words::file_name(lot.name(self.commit))))
        });
        div()
            .id("timelapse-scene")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.eye.scroll(event);
                cx.notify();
            }))
            .child(canvas)
            .children(names)
            .child(div().absolute().top_3().left_3().w(px(180.)).child(self.legend(story, p)))
            .child(
                v_flex()
                    .absolute()
                    .top_3()
                    .right_3()
                    .w(px(230.))
                    .gap_2()
                    .children(self.facts(story, p, cx))
                    .children(self.picked(story, p, cx)),
            )
            .child(
                Button::new("timelapse-fit")
                    .absolute()
                    .left_3()
                    .bottom_3()
                    .ghost()
                    .small()
                    .icon(Icon::empty().path("icons/maximize.svg"))
                    .tooltip("Fit the whole city")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fit();
                        cx.notify();
                    })),
            )
            .children(tip)
            .into_any_element()
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.eye.down(event);
    }
}

impl Render for Timelapse {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let load = self.kit.library.update(cx, |library, cx| library.history(cx));
        if let Load::Ready(history) = &load {
            self.arrange(history, cx);
        }
        self.step(window, cx);
        let page = v_flex().id("timelapse").size_full().track_focus(&self.focus);
        if let Some(message) = parts::history_message(p, &load) {
            return page.child(message);
        }
        let Some(story) = self.story.clone() else {
            return page.child(parts::message(p, "Laying out every file that ever existed."));
        };
        page.on_key_down(cx.listener(Self::key_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.let_go()))
            .on_mouse_up_out(MouseButton::Right, cx.listener(|this, _, _, _| this.let_go()))
            .child(self.scene(&story, p, cx))
            .child(self.dock(&story, p, cx))
    }
}

impl Timelapse {
    fn let_go(&mut self) {
        self.scrubbing = false;
        self.eye.cancel();
    }
}

/// Which sides of a building face the camera, and how much light they get.
struct Light {
    near: V2,
    sides: V2,
}

impl Light {
    fn new(city: &City, yaw: f32) -> Self {
        let toward = |ground: V2| (city.at(ground, 0.0) - city.at(v2(0.0, 0.0), 0.0)).y.signum();
        let near = v2(toward(v2(1.0, 0.0)), toward(v2(0.0, 1.0)));
        let shade = |right: f32| 0.82 - 0.14 * right;
        Self { near, sides: v2(shade(near.x * yaw.cos()), shade(near.y * yaw.sin())) }
    }

    /// A tower of cubes whose last one may still be growing.
    fn building(&self, city: &mut City, at: V2, half: f32, tall: f32, zoom: f32, color: Hsla) {
        let cube = half * 2.0;
        if cube * zoom < 3.0 {
            // A few pixels across there are no sides to tell apart.
            let (foot, roof, side) = (city.at(at, 0.0), city.at(at, tall), v2(half * zoom, 0.0));
            city.shapes.push(Shape::Face([roof - side, roof + side, foot + side, foot - side], color));
            return;
        }
        // Seams between cubes nobody could see would only cost time in a large city.
        let floors = if cube * zoom > 7.0 { (tall / cube).ceil().max(1.0) as usize } else { 1 };
        let (x, y) = (at.x + self.near.x * half, at.y + self.near.y * half);
        let (low, high) = (at - v2(half, half), at + v2(half, half));
        for floor in 0..floors {
            let bottom = floor as f32 * cube;
            let top = if floor + 1 == floors { tall } else { bottom + cube };
            let color = if floor % 2 == 0 { color } else { lit(color, 0.93) };
            for (a, b, light) in
                [(v2(x, low.y), v2(x, high.y), self.sides.x), (v2(low.x, y), v2(high.x, y), self.sides.y)]
            {
                let corners = [city.at(a, top), city.at(b, top), city.at(b, bottom), city.at(a, bottom)];
                city.shapes.push(Shape::Face(corners, lit(color, light)));
            }
        }
        let roof = [low, v2(high.x, low.y), high, v2(low.x, high.y)].map(|corner| city.at(corner, tall));
        city.shapes.push(Shape::Face(roof, lit(color, 1.14)));
    }
}

/// A small plate, where nobody could count its cells.
fn octagon(city: &mut City, middle: V2, radius: f32, color: Hsla) {
    let corner = |ix: usize| {
        let (sin, cos) = ((ix as f32 + 0.5) * std::f32::consts::FRAC_PI_4).sin_cos();
        city.at(middle + v2(cos, sin) * radius, 0.0)
    };
    let faces = [[0, 1, 2, 3], [0, 3, 4, 7], [4, 5, 6, 7]].map(|face| Shape::Face(face.map(corner), color));
    city.shapes.extend(faces);
}

/// Names that keep clear of each other and of the edge.
struct Names {
    view: V2,
    taken: Vec<(V2, f32)>,
    labels: Vec<Label>,
}

impl Names {
    fn place(&mut self, at: V2, text: impl Into<SharedString>, strong: bool) {
        let text = text.into();
        let wide = width(&text);
        let clear =
            |(other, w): &(V2, f32)| (other.x - at.x).abs() > (w + wide) * 0.5 + 6.0 || (other.y - at.y).abs() > 17.0;
        let half = wide * 0.5;
        let inside = at.x > half && at.x < self.view.x - half && at.y > 10.0 && at.y < self.view.y - 10.0;
        if inside && self.taken.iter().all(clear) {
            self.taken.push((at, wide));
            self.labels.push(Label { at, text, strong });
        }
    }
}

fn paint_strip(bounds: Bounds<Pixels>, growth: &Growth, commit: usize, limit: usize, p: Palette, window: &mut Window) {
    let (first, span) = span(growth);
    let place = |at: f64| bounds.size.width * ((at - first) / span) as f32;
    let (now, end) = (growth.moments[commit].at, growth.moments[limit].at);
    let most = growth.weeks.iter().map(|week| week.added.max(week.removed)).max().unwrap_or(0).max(1) as f32;
    let middle = bounds.size.height * 0.66;
    let step = bounds.size.width / growth.weeks.len().max(1) as f32;
    let wide = if step > px(3.0) { step - px(1.0) } else { step.max(px(1.0)) };
    let mut bar = |x: Pixels, y: Pixels, w: Pixels, h: Pixels, color: Hsla| {
        window.paint_quad(fill(Bounds::new(bounds.origin + point(x, y), size(w, h)), color));
    };
    for week in growth.weeks.iter().take_while(|week| week.from <= end) {
        let rest = if week.from <= now { 0.3 } else { 0.75 };
        let tall = |lines: u32, room: Pixels| room * (lines as f32 / most).sqrt();
        let (up, down) = (tall(week.added, middle), tall(week.removed, bounds.size.height - middle));
        bar(place(week.from), middle - up, wide, up, mix(p.leaf, p.bg, rest));
        bar(place(week.from), middle, wide, down, mix(p.coral, p.bg, rest));
    }
    bar(px(0.0), middle, bounds.size.width, px(1.0), p.line_strong);
    let x = place(now).min(bounds.size.width - px(2.0));
    bar(x, px(0.0), px(2.0), bounds.size.height, p.text);
    bar(x - px(3.0), px(0.0), px(8.0), px(6.0), p.text);
}

/// The time the strip starts at and how much it covers.
fn span(growth: &Growth) -> (f64, f64) {
    let first = growth.weeks.first().map_or(0.0, |week| week.from);
    (first, growth.weeks.len().max(1) as f64 * 7.0 * 86_400_000.0)
}

/// Everything about the camera that changes the picture.
fn look(camera: &Camera) -> [f32; 8] {
    let [x, y, z] = [0, 1, 2].map(|ix| camera.focus[ix].value);
    let view = camera.viewport;
    [x, y, z, camera.zoom.value, camera.yaw.value, camera.pitch.value, view.x, view.y]
}

/// Commits until a change has lost its colour. A long history plays faster, so it takes more of them.
fn fade(commits: usize) -> f32 {
    (commits as f32 / 50.0).clamp(8.0, 100.0)
}

fn author_color(p: &Palette, author: u32) -> Hsla {
    [p.lime, p.amber, p.coral, p.leaf, p.violet].get(author as usize).copied().unwrap_or(p.sky)
}

/// The quiet colour of a folder. Full colours are for what just changed.
fn tint(p: &Palette, folder: &str) -> Hsla {
    let hues = [p.leaf, p.sky, p.violet, p.amber, p.bark, p.moss, p.accent, p.coral];
    let pick = Rng::from_text(folder).unit() * hues.len() as f32;
    mix(hues[pick as usize % hues.len()], p.line_strong, 0.78)
}

/// The last two parts of a folder path, which tell apart folders of one name.
fn short_folder(path: &str) -> String {
    let parts: Vec<&str> = path.rsplit('/').take(2).collect();
    if path.is_empty() { "top folder".into() } else { parts.into_iter().rev().collect::<Vec<_>>().join("/") }
}

/// "12,345"
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

fn width(text: &str) -> f32 {
    text.chars().count() as f32 * 6.6
}
