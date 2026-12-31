//! Time-lapse of one file: every edit agents made to it, played like a film.
//!
//! Lines that stay glide to their new place, removed ones fade and new ones are written in.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use banyan_client::insight::lapse::{self, Lapse, Moved};
use banyan_scene::anim::Follow;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ClipboardItem, Context, Div, Entity, FocusHandle, KeyDownEvent, MouseButton,
    MouseMoveEvent, Pixels, Role, ScrollEvent, SharedString, StyledText, Task, Window, canvas, div, fill, point, px,
    relative, size,
};

use crate::settings::Settings;
use crate::state::{AppState, PointedFile};
use crate::theme::Palette;
use crate::views::insight::kit;
use crate::views::insight::story::save::{self, Saving};
use crate::views::lapse_page;
use crate::views::look;
use crate::views::map::{agent_color, paths};
use crate::words;

const ROW: f32 = 19.0;
/// How long one edit takes to play, and how long the result stands before the next.
const CHANGE: Duration = Duration::from_millis(900);
const HOLD: Duration = Duration::from_millis(700);
/// A jump over many edits is a look at the result, so it goes faster.
const JUMP: Duration = Duration::from_millis(420);
const SPEEDS: [f32; 3] = [1.0, 2.0, 4.0];
/// Rows drawn above and below the visible ones, for lines that glide in.
const SPARE: f32 = 2.0;

pub struct FileLapse {
    path: String,
    folder: String,
    saving: Saving,
    focus: FocusHandle,
    story: Option<Arc<Lapse>>,
    colours: Arc<Vec<look::Line>>,
    problem: Option<SharedString>,
    /// The version on screen, and the one it comes from while it changes.
    version: usize,
    moves: Rc<Vec<Moved>>,
    since: Instant,
    length: Duration,
    playing: bool,
    speed: usize,
    scroll: Follow,
    last: Instant,
    height: f32,
    /// Where the shown edit is: its first line and how many.
    spot: (u32, u32),
    _load: Task<()>,
    _next: Option<Task<()>>,
}

pub fn open(state: &Entity<AppState>, file: &PointedFile, window: &mut Window, cx: &mut App) {
    let whole = paths::resolve(&file.path, &file.folder);
    let path = paths::within(&whole, &file.folder).unwrap_or(whole);
    let view = cx.new(|cx| FileLapse::new(state, file.folder.clone(), path.clone(), window, cx));
    let focus = view.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog: Dialog, window, _| {
        let room = window.viewport_size();
        let height = (room.height - px(120.)).clamp(px(320.), px(860.));
        dialog
            .title("Time-lapse")
            .shadow(Vec::new())
            .on_ok(|_, _, _| false)
            .w((room.width - px(48.)).min(px(1080.)))
            .margin_top(((room.height - height - px(70.)) / 2.).max(px(8.)))
            .child(div().h(height).child(view.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

impl FileLapse {
    fn new(state: &Entity<AppState>, folder: String, path: String, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let app = state.read(cx);
        let theme = cx.theme().highlight_theme.clone();
        let (agents, edits) = lapse::edits(&app.store, app.family().iter(), &folder, &path);
        let demo = app.demo.clone().map(|seed| (seed, app.moment()));
        let (api, wanted) = (app.api.clone(), path.clone());
        let project_folder = folder.clone();
        let load = cx.spawn(async move |this, cx| {
            let made = cx.background_spawn(async move {
                let story = match (demo, api) {
                    (Some((seed, now)), _) => lapse::demo(&wanted, now, &seed.diffs).unwrap_or_default(),
                    // A file that is gone was deleted by the last edit, and starts from nothing.
                    (None, Some(api)) => {
                        let now = api.fs_read(&folder, &wanted).await.unwrap_or_default();
                        Lapse::new(&now, agents, edits)
                    }
                    (None, None) => Lapse::default(),
                };
                let colours = colour(&story, &wanted, &theme);
                (story, colours)
            });
            let (story, colours) = made.await;
            this.update(cx, |this, cx| this.arrived(story, colours, cx)).ok();
        });
        Self {
            path,
            folder: project_folder,
            saving: Saving::default(),
            focus: cx.focus_handle(),
            story: None,
            colours: Arc::default(),
            problem: None,
            version: 0,
            moves: Rc::default(),
            since: Instant::now(),
            length: CHANGE,
            playing: false,
            speed: 0,
            scroll: Follow::at(0.0),
            last: Instant::now(),
            height: 0.0,
            spot: (0, 0),
            _load: load,
            _next: None,
        }
    }

    fn arrived(&mut self, story: Lapse, colours: Vec<look::Line>, cx: &mut Context<Self>) {
        if story.steps.is_empty() {
            self.problem = Some(match story.unknown {
                0 => "No agent changed this file in this session.".into(),
                _ => "The edits no longer fit the file, because something else changed it as well.".into(),
            });
            return cx.notify();
        }
        self.moves = Rc::new(story.between(0, 0));
        (self.story, self.colours) = (Some(Arc::new(story)), Arc::new(colours));
        // The file as it was stands for a moment, so that the first edit is seen happening.
        self.playing = true;
        self.show(0, cx);
    }

    fn last_version(&self) -> usize {
        self.story.as_ref().map_or(0, |story| story.steps.len())
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        self.playing = true;
        let next = if self.version >= self.last_version() { 0 } else { self.version + 1 };
        self.show(next, cx);
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if !self.playing {
            return self.play(cx);
        }
        self.playing = false;
        self._next = None;
        cx.notify();
    }

    fn pause_at(&mut self, version: usize, cx: &mut Context<Self>) {
        self.playing = false;
        self._next = None;
        if version != self.version {
            self.show(version, cx);
        }
        cx.notify();
    }

    fn show(&mut self, version: usize, cx: &mut Context<Self>) {
        let Some(story) = self.story.clone() else { return };
        let version = version.min(story.steps.len());
        self.moves = Rc::new(story.between(self.version, version));
        let near = version.abs_diff(self.version) == 1;
        self.length = if near { CHANGE.div_f32(SPEEDS[self.speed]) } else { JUMP };
        // Going back, the place to look at is where the edit that is taken back was.
        let step = if version >= self.version { version.checked_sub(1) } else { Some(version) };
        self.version = version;
        (self.since, self.last) = (Instant::now(), Instant::now());
        self.spot = step.and_then(|step| story.steps.get(step)).map_or((0, 0), |step| step.spot);
        self.look_at_spot(&story);
        if self.playing {
            let wait = self.length + HOLD.div_f32(SPEEDS[self.speed]);
            self._next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    if this.version < this.last_version() {
                        return this.show(this.version + 1, cx);
                    }
                    this.playing = false;
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    fn look_at_spot(&mut self, story: &Lapse) {
        let (lines, (at, count)) = (story.versions[self.version].len() as f32, self.spot);
        self.scroll.target = follow(self.scroll.target, self.height / ROW, lines, at as f32, count as f32);
    }

    /// The room for the code is known only once it is laid out, and again when the window changes.
    fn measured(&mut self, height: f32, cx: &mut Context<Self>) {
        self.height = height;
        if let Some(story) = self.story.clone() {
            self.look_at_spot(&story);
            self.scroll.snap(self.scroll.target);
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() || self.story.is_none() {
            return;
        }
        match event.keystroke.key.as_str() {
            "space" => self.toggle(cx),
            "left" => self.pause_at(self.version.saturating_sub(1), cx),
            "right" => self.pause_at((self.version + 1).min(self.last_version()), cx),
            "home" => self.pause_at(0, cx),
            "end" => self.pause_at(self.last_version(), cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let by = f32::from(event.delta.pixel_delta(px(ROW)).y) / ROW;
        let lines = self.story.as_ref().map_or(0, |story| story.versions[self.version].len()) as f32;
        let most = (lines - self.height / ROW + 1.0).max(0.0);
        let to = (self.scroll.target - by).clamp(0.0, most);
        self.scroll.snap(to);
        cx.stop_propagation();
        cx.notify();
    }

    fn header(&self, story: &Lapse, p: Palette) -> AnyElement {
        let name = words::file_name(&self.path);
        let folder = self.path.strip_suffix(name.as_str()).unwrap_or_default().trim_end_matches('/').to_owned();
        let mut wrote = vec![0usize; story.agents.len()];
        for line in &story.versions[self.version] {
            if let Some(agent) = story.author(*line).filter(|agent| *agent < wrote.len()) {
                wrote[agent] += 1;
            }
        }
        let agents = story.agents.iter().enumerate().map(|(ix, agent)| {
            let title = agent.title.clone();
            h_flex()
                .id(("lapse-agent", ix))
                .flex_none()
                .gap_1()
                .text_xs()
                .child(div().size(px(9.)).flex_none().bg(agent_color(p, ix)))
                .child(words::capital(&agent.name))
                .child(div().text_color(p.muted).child(match wrote[ix] {
                    1 => "1 line".to_owned(),
                    many => format!("{many} lines"),
                }))
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
        });
        h_flex()
            .flex_none()
            .pb_2()
            .gap_2()
            .child(div().flex_none().text_sm().font_medium().child(name))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.muted).child(folder))
            .child(h_flex().flex_none().gap_3().children(agents))
            .into_any_element()
    }

    /// The lines around the scroll place, each where it is `along` the way.
    fn code(&self, story: &Lapse, along: f32, p: Palette, cx: &App) -> AnyElement {
        let glide = glide(along);
        let gone = (along / 0.35).clamp(0.0, 1.0);
        let total = story.versions[self.version].len();
        let gutter = 26.0 + 7.6 * (total.max(1).ilog10() + 1) as f32;
        let top = self.scroll.value;
        let shown = top - SPARE..top + self.height / ROW + SPARE;
        let current = self.version.checked_sub(1).map(|step| step as u32);
        let fresh = self.moves.iter().filter(|line| line.from.is_none()).count().max(1) as f32;
        let mut written = 0.0;
        let mut rows: Vec<AnyElement> = Vec::with_capacity(80);
        for (at, line) in self.moves.iter().enumerate() {
            // New lines are written one after the other, from left to right, once the others made room.
            let start = 0.5 + 0.3 * written / fresh;
            let (row, seen, write) = match (line.from, line.to) {
                (Some(from), Some(to)) => (from as f32 + (to as f32 - from as f32) * glide, 1.0, 1.0),
                (Some(from), None) if gone < 1.0 => (from as f32, 1.0 - gone, 1.0),
                (None, Some(to)) => {
                    written += 1.0;
                    let write = ((along - start) / 0.2).clamp(0.0, 1.0);
                    (to as f32, if write > 0.0 { 1.0 } else { 0.0 }, write)
                }
                _ => continue,
            };
            if !shown.contains(&row) || seen <= 0.0 {
                continue;
            }
            let (Some(text), known) = (self.colours.get(line.line as usize), &story.lines[line.line as usize]) else {
                continue;
            };
            let author = story.author(line.line).map(|agent| agent_color(p, agent));
            let tint = match line.to {
                None => Some(p.coral.opacity(0.18)),
                Some(_) if known.step.is_some() && known.step == current => Some(p.leaf.opacity(0.13)),
                _ => None,
            };
            rows.push(
                h_flex()
                    .id(at)
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px((row - top) * ROW))
                    .h(px(ROW))
                    .opacity(seen)
                    .when_some(tint, |row, tint| row.bg(tint))
                    .child(div().w(px(3.)).h_full().flex_none().when_some(author, |bar, color| bar.bg(color)))
                    .child(
                        div()
                            .w(px(gutter))
                            .flex_none()
                            .pr_3()
                            .text_right()
                            .text_color(p.faint)
                            .children(line.to.map(|to| (to + 1).to_string())),
                    )
                    .child(
                        div().flex_1().min_w_0().h_full().child(
                            div()
                                .h_full()
                                .w(relative(write))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(StyledText::new(text.text.clone()).with_highlights(text.colours.clone())),
                        ),
                    )
                    .into_any_element(),
            );
        }
        let nothing = total == 0 && gone >= 1.0;
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .when(nothing, |code| {
                let text = match self.version {
                    0 => "The file does not exist yet",
                    _ => "The file is empty or gone",
                };
                code.flex().items_center().justify_center().text_color(p.faint).child(text)
            })
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(12.5))
            .line_height(px(ROW))
            .children(rows)
            .into_any_element()
    }

    /// The whole file beside the code, in the colours of who wrote what.
    fn overview(&self, story: &Arc<Lapse>, along: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let glide = glide(along);
        let (story, moves, colours) = (story.clone(), self.moves.clone(), self.colours.clone());
        let (top, visible, height) = (self.scroll.value, self.height / ROW, self.height);
        let total = story.versions[self.version].len() as f32;
        let step = (height / total.max(1.0)).min(3.0);
        let this = cx.entity();
        let go = move |at: Pixels, bounds: Bounds<Pixels>, cx: &mut App| {
            let row = f32::from(at - bounds.top()) / step.max(0.01) - visible / 2.0;
            this.update(cx, |this, cx| {
                this.scroll.target = row.clamp(0.0, (total - visible + 1.0).max(0.0));
                this.last = Instant::now();
                cx.notify();
            });
        };
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width) - 10.0;
                let mut last = f32::MIN;
                let bar = |y: f32, width: f32, high: f32| {
                    let from = point(bounds.left() + px(6.), bounds.top() + px(y));
                    Bounds { origin: from, size: size(px(width), px(high)) }
                };
                for line in moves.iter() {
                    let Some(to) = line.to else { continue };
                    let from = line.from.unwrap_or(to) as f32;
                    let y = (from + (to as f32 - from) * glide) * step;
                    // A long file has more lines than the strip has pixels.
                    if y < last + 1.0 && line.from.is_some() {
                        continue;
                    }
                    let Some(text) = colours.get(line.line as usize) else { continue };
                    let indent = text.text.len() - text.text.trim_start().len();
                    let (from, long) = (indent.min(60) as f32 / 90.0, text.text.len().min(90) as f32 / 90.0);
                    if long <= from {
                        continue;
                    }
                    last = y;
                    let color = story.author(line.line).map_or(p.line_strong, |agent| agent_color(p, agent));
                    let mut place = bar(y, width * (long - from), (step * 0.7).max(1.0));
                    place.origin.x += px(width * from);
                    window.paint_quad(fill(place, color));
                }
                if total > visible {
                    window.paint_quad(fill(bar(top * step, width, visible * step), p.text.opacity(0.08)));
                }
                let press = go.clone();
                window.on_mouse_event(move |event: &gpui_kit::MouseDownEvent, phase, _, cx| {
                    if phase.bubble() && event.button == MouseButton::Left && bounds.contains(&event.position) {
                        press(event.position.y, bounds, cx);
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    let held = event.pressed_button == Some(MouseButton::Left);
                    if phase.bubble() && held && bounds.contains(&event.position) {
                        go(event.position.y, bounds, cx);
                    }
                });
            },
        )
        .w(px(84.))
        .h_full()
        .flex_none()
        .into_any_element()
    }

    /// One bar for each edit, as tall as the edit is large.
    fn track(&self, story: &Lapse, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let largest = story.steps.iter().map(|step| step.added + step.removed).max().unwrap_or(1).max(1) as f32;
        let cells = (0..=story.steps.len()).map(|version| {
            let step = version.checked_sub(1).and_then(|step| story.steps.get(step));
            let share = step.map_or(0.0, |step| ((step.added + step.removed) as f32 / largest).sqrt());
            let color = step.map_or(p.line_strong, |step| agent_color(p, step.agent));
            let label: SharedString = match step {
                None => "Before the first edit".into(),
                Some(step) => {
                    let agent =
                        story.agents.get(step.agent).map_or_else(String::new, |agent| words::capital(&agent.name));
                    format!("{agent}, {}, +{} −{}", words::clock(step.at), step.added, step.removed).into()
                }
            };
            let tip = label.clone();
            let here = version == self.version;
            div()
                .id(("lapse-step", version))
                .role(Role::Button)
                .aria_label(label)
                .flex_1()
                .max_w(px(64.))
                .h_full()
                .px(px(if story.steps.len() > 120 { 0. } else { 1. }))
                .flex()
                .flex_col()
                .justify_end()
                .cursor_pointer()
                .hover(|cell| cell.bg(p.lifted))
                .when(here, |cell| cell.bg(p.lifted))
                .child(div().w_full().h(px(4.0 + 22.0 * share)).bg(if version <= self.version {
                    color
                } else {
                    color.opacity(0.35)
                }))
                .child(div().mt(px(3.)).w_full().h(px(2.)).when(here, |mark| mark.bg(p.text)))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.pause_at(version, cx)))
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if event.pressed_button == Some(MouseButton::Left) && this.version != version {
                        this.pause_at(version, cx);
                    }
                }))
        });
        h_flex().flex_1().min_w_0().h(px(36.)).items_end().children(cells).into_any_element()
    }

    /// Asks where the page goes, then builds and writes it off the main thread, as the story view does.
    fn save_page(&mut self, cx: &mut Context<Self>) {
        if self.saving.run.is_some() {
            return;
        }
        let (Some(story), colours) = (self.story.clone(), self.colours.clone()) else {
            return;
        };
        let folder = save::folder(&self.folder);
        let name = lapse_page::file_name(&self.path);
        let path_text = self.path.clone();
        let palette = Palette::of(cx);
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        self.saving.result = None;
        self.saving.run = Some(cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let (path, chosen_for) = match picked {
                Ok(Ok(Some(path))) => (Some(save::with_ending(path)), false),
                Ok(Ok(None)) => (None, false),
                _ => (Some(save::free_path(&folder, &name)), true),
            };
            let Some(path) = path else {
                this.update(cx, |this, cx| {
                    this.saving.run = None;
                    cx.notify();
                })
                .ok();
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (html, hidden) = lapse_page::page(&story, &path_text, &colours, palette);
                    save::write_saved(path, html, hidden, chosen_for)
                })
                .await;
            this.update(cx, |this, cx| {
                (this.saving.run, this.saving.asking, this.saving.result) = (None, false, Some(result));
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn save_card(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let result = self.saving.result.as_ref()?;
        let card = kit::card(p, cx).text_sm();
        let close = |id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            Button::new(id).small().ghost().label(label).on_click(cx.listener(|this, _, _, cx| {
                this.saving.close();
                cx.notify();
            }))
        };
        Some(match result {
            Ok(saved) => {
                let shown = saved.path.display().to_string();
                let reveal = saved.path.clone();
                let copy = shown.clone();
                card.child(div().child(format!("Saved to {shown}")))
                    .when(saved.hidden > 0, |card| card.child(kit::note(save::kept_out(saved.hidden), p)))
                    .when(saved.chosen_for, |card| {
                        card.child(kit::note("No save dialog could be opened, so this folder was used.", p))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("lapse-show-file")
                                    .small()
                                    .label("Show in folder")
                                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                            )
                            .child(Button::new("lapse-copy-path").small().label("Copy path").on_click(
                                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())),
                            ))
                            .child(close("lapse-save-done", "Done", cx)),
                    )
            }
            Err(reason) => card
                .child(div().text_color(p.coral).child(format!("Could not save the page: {reason}")))
                .child(h_flex().child(close("lapse-save-close", "Close", cx))),
        })
    }

    fn controls(&self, story: &Lapse, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let last = story.steps.len();
        let button = |id: &'static str, icon: IconName, tip: &'static str| {
            Button::new(id).ghost().small().icon(icon).tooltip(tip)
        };
        let step = self.version.checked_sub(1).and_then(|step| story.steps.get(step));
        let line = match step {
            None => h_flex().child("Before the first edit"),
            Some(step) => {
                let agent = story.agents.get(step.agent);
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(div().flex_none().child(format!("Edit {} of {last}", self.version)))
                    .children(agent.map(|agent| {
                        let text = format!("{}: {}", words::capital(&agent.name), agent.title);
                        div().min_w_0().truncate().text_color(p.muted).child(text)
                    }))
                    .child(div().flex_none().text_color(p.muted).child(words::clock(step.at)))
                    .child(div().flex_none().text_color(p.leaf).child(format!("+{}", step.added)))
                    .child(div().flex_none().text_color(p.coral).child(format!("−{}", step.removed)))
            }
        };
        let unknown = (story.unknown > 0).then(|| match story.unknown {
            1 => "1 earlier edit no longer fits the file".to_owned(),
            many => format!("{many} earlier edits no longer fit the file"),
        });
        v_flex()
            .flex_none()
            .pt_2()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(line.flex_1())
                    .children(unknown.map(|text| div().flex_none().text_xs().text_color(p.faint).child(text))),
            )
            .children(self.save_card(p, cx))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        button("lapse-prev", IconName::SkipBack, "Previous edit (left)")
                            .disabled(self.version == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.pause_at(this.version.saturating_sub(1), cx))),
                    )
                    .child(
                        match self.playing {
                            true => button("lapse-play", IconName::Pause, "Pause (space)"),
                            false => button("lapse-play", IconName::Play, "Play (space)"),
                        }
                        .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
                    )
                    .child(
                        button("lapse-next", IconName::SkipForward, "Next edit (right)")
                            .disabled(self.version == last)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pause_at((this.version + 1).min(this.last_version()), cx)
                            })),
                    )
                    .child(
                        Button::new("lapse-speed")
                            .ghost()
                            .small()
                            .label(format!("{}x", SPEEDS[self.speed] as i32))
                            .tooltip("Playback speed")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.speed = (this.speed + 1) % SPEEDS.len();
                                cx.notify();
                            })),
                    )
                    .child(
                        button(
                            "lapse-save-page",
                            IconName::FileDown,
                            "Save as a page. The page contains the file text.",
                        )
                        .accessibility_label("Save as a page")
                        .disabled(self.saving.run.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.save_page(cx))),
                    )
                    .child(self.track(story, p, cx)),
            )
            .into_any_element()
    }
}

impl Render for FileLapse {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let motion = Settings::get(cx).effects.motion;
        let root = v_flex().id("lapse").track_focus(&self.focus).size_full().on_key_down(cx.listener(Self::key_down));
        let Some(story) = self.story.clone() else {
            let text = self.problem.clone().unwrap_or_else(|| "Reading the edits".into());
            return root.items_center().justify_center().text_sm().text_color(p.muted).child(text);
        };
        let along = match motion {
            true => (self.since.elapsed().as_secs_f32() / self.length.as_secs_f32()).min(1.0),
            false => 1.0,
        };
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = Instant::now();
        let gliding = self.scroll.step(if motion { dt } else { 10.0 }, 9.0);
        if along < 1.0 || gliding {
            window.request_animation_frame();
        }
        let this = cx.entity();
        let measure = canvas(
            move |bounds: Bounds<Pixels>, window, cx| {
                let height = f32::from(bounds.size.height);
                if this.read(cx).height != height {
                    window.on_next_frame(move |_, cx| {
                        this.update(cx, |this, cx| this.measured(height, cx));
                    });
                }
            },
            |_, _, _, _| {},
        );
        let code = self.code(&story, along, p, cx);
        let overview = self.overview(&story, along, p, cx);
        root.child(self.header(&story, p))
            .child(
                h_flex()
                    .id("lapse-code")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(p.line)
                    .rounded(p.corners.normal)
                    .overflow_hidden()
                    .bg(p.bg)
                    .on_scroll(cx.listener(Self::wheel))
                    .child(measure.absolute().size_full())
                    .child(code)
                    .child(overview),
            )
            .child(self.controls(&story, p, cx))
    }
}

/// How far the lines that stay have moved: after the removed ones faded and before the new ones are written.
fn glide(along: f32) -> f32 {
    let t = ((along - 0.1) / 0.42).clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t.powi(3) } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

/// The first row to show so that a change of `count` lines at `at` can be seen. It stays where it is when it can.
fn follow(top: f32, visible: f32, lines: f32, at: f32, count: f32) -> f32 {
    let most = (lines - visible + 1.0).max(0.0);
    let margin = 2.0f32.min(visible / 4.0);
    let fits = count + margin * 2.0 <= visible;
    if fits && at >= top + margin && at + count <= top + visible - margin {
        return top.min(most);
    }
    let start = if fits { at + count / 2.0 - visible / 2.0 } else { at - margin };
    start.clamp(0.0, most)
}

/// Colours every line that ever was. Each version is read whole, so a line gets the colours it has in its place.
pub(crate) fn colour(
    story: &Lapse,
    path: &str,
    theme: &gpui_kit::component::highlighter::HighlightTheme,
) -> Vec<look::Line> {
    /// Beyond this only the last version is read, and older lines stay plain.
    const MOST: usize = 6_000_000;
    let mut lines: Vec<look::Line> =
        story.lines.iter().map(|line| look::plain(&line.text)).collect::<Vec<look::Line>>();
    let mut done = vec![false; lines.len()];
    let mut read = 0;
    for version in story.versions.iter().rev() {
        if version.iter().all(|line| done[*line as usize]) || read > MOST {
            continue;
        }
        let text = version.iter().fold(String::new(), |text, line| text + &story.lines[*line as usize].text + "\n");
        read += text.len();
        for (line, coloured) in version.iter().zip(look::coloured(path, &text, theme)) {
            if !std::mem::replace(&mut done[*line as usize], true) {
                lines[*line as usize] = coloured;
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use gpui_kit::HighlightStyle;

    use super::*;

    #[test]
    fn the_view_moves_only_when_the_change_is_out_of_sight() {
        assert_eq!(follow(10.0, 30.0, 200.0, 15.0, 5.0), 10.0, "it can be seen");
        assert_eq!(follow(10.0, 30.0, 200.0, 100.0, 4.0), 87.0, "in the middle");
        assert_eq!(follow(10.0, 30.0, 200.0, 100.0, 80.0), 98.0, "a large one from its start");
        assert_eq!(follow(10.0, 30.0, 200.0, 199.0, 1.0), 171.0, "not past the end");
        assert_eq!(follow(150.0, 30.0, 12.0, 3.0, 1.0), 0.0, "a file that got short");
    }

    #[test]
    fn every_line_gets_the_colours_of_its_place() {
        let theme = gpui_kit::component::highlighter::HighlightTheme::default_dark();
        let story = lapse::demo("src/auth/passkey-routes.ts", 0.0, &[]).unwrap();
        let lines = colour(&story, "src/auth/passkey-routes.ts", &theme);
        assert_eq!(lines.len(), story.lines.len());
        for (line, known) in lines.iter().zip(&story.lines) {
            assert_eq!(&*line.text, known.text);
        }
        let coloured = |colours: &[(Range<usize>, HighlightStyle)]| !colours.is_empty();
        assert!(lines.iter().filter(|line| line.text.contains("await")).all(|line| coloured(&line.colours)));
    }
}
