//! Follow: what every agent has in hand, now or at the moment the timeline shows. The file it reads,
//! the code it types while it types it, the command it runs and what that prints.

use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::Duration;

use banyan_client::model::*;
use banyan_client::store::Transcript;
use banyan_client::{Api, Id, ToolKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, AsyncApp, Context, Entity, Global, Role, ScrollHandle, ScrollStrategy,
    SharedString, StyledText, Subscription, Task, UniformListScrollHandle, WeakEntity, Window, canvas, div, px,
    relative, uniform_list,
};
use rustc_hash::FxHasher;
use serde_json::Value;

use crate::own::split;
use crate::settings::Settings;
use crate::state::{AppState, Signal, Stage};
use crate::theme::Palette;
use crate::views::chat::{diff_lines, diff_text};
use crate::views::fleet::working_at;
use crate::views::look::{self, Line};
use crate::views::map::agent_color;
use crate::words;

const ROW: f32 = 19.0;
/// More agents than this at once are too small to read.
const MOST: usize = 6;
/// Streaming text changes many times a second. A page is made again at most this often.
const PACE: Duration = Duration::from_millis(60);
/// How often a running command is asked for what it printed since.
const LISTEN: Duration = Duration::from_millis(350);
/// Of a command that prints without end, this much of the end is kept.
const HEARD: usize = 200_000;
/// A longer page is cut: its end for a command, its start for all else.
const LONGEST: usize = 20_000;

/// Follow shows only the agent whose chat is open, instead of everyone at work.
#[derive(Default)]
struct Alone(bool);

impl Global for Alone {}

pub struct FollowView {
    state: Entity<AppState>,
    /// A small pane inside another page, for the agent chosen there. None for the page itself.
    inside: Option<Stage>,
    panes: Vec<Pane>,
    /// Agents at work that have no pane.
    more: usize,
    room: Rc<Cell<(f32, f32)>>,
    stale: bool,
    _subscriptions: [Subscription; 1],
}

struct Pane {
    agent: Id,
    name: SharedString,
    slot: usize,
    step: Option<Step>,
    /// The step and the state of it that `page` was made from.
    made: u64,
    page: Page,
    /// Which step `page` belongs to, so that a new one can come in with a movement.
    shown: SharedString,
    /// The running command and what it printed so far. The store only learns that when it ends.
    heard: Option<Heard>,
    list: UniformListScrollHandle,
    prose: ScrollHandle,
    load: Option<Task<()>>,
}

struct Heard {
    shell: String,
    text: String,
    _listen: Task<()>,
}

/// The one thing an agent does at a moment.
#[derive(Clone, Debug, PartialEq)]
struct Step {
    id: SharedString,
    kind: Option<ToolKind>,
    verb: SharedString,
    target: SharedString,
    live: bool,
    failed: bool,
    /// The command that runs, as the service names it.
    shell: Option<String>,
    /// Changes whenever there is more to show.
    mark: u64,
}

/// What there is to show of a step, copied out of the store so that a page can be made off the main thread.
#[derive(Debug, PartialEq)]
enum Raw {
    Read { path: String, text: String },
    Change { path: String, diff: String },
    Command { command: String, output: String },
    Plain(String),
    Prose { text: String, thought: bool },
    Nothing,
}

#[derive(Clone)]
enum Page {
    Rows(Rc<Vec<Row>>),
    Prose { text: SharedString, thought: bool },
    Nothing,
}

enum Made {
    Rows(Vec<Row>),
    Prose { text: String, thought: bool },
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sign {
    Same,
    Added,
    Removed,
    /// Lines left out between two parts of a diff.
    Gap,
    Command,
}

struct Row {
    number: Option<u32>,
    sign: Sign,
    line: Line,
}

impl FollowView {
    pub fn new(state: Entity<AppState>, inside: Option<Stage>, cx: &mut Context<Self>) -> Self {
        let changed = cx.subscribe(&state, |this, _, signal, cx| {
            if matches!(signal, Signal::Store(_) | Signal::Active | Signal::Focus | Signal::Playhead | Signal::Stage) {
                this.stale = true;
                cx.notify();
            }
        });
        Self { state, inside, panes: Vec::new(), more: 0, room: Rc::default(), stale: true, _subscriptions: [changed] }
    }

    /// Looks at what every agent does and starts making the pages that are out of date. Runs when the view
    /// is drawn, so a hidden one costs nothing.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let alone = self.alone(cx);
        let state = self.state.read(cx);
        let (moment, live) = (state.moment(), state.is_live());
        let family = state.family();
        let working = |id: &&Id| {
            let transcript = state.store.transcript(id);
            state.store.session(id).is_some_and(|session| working_at(session, transcript, moment, live))
        };
        let mut wanted: Vec<Id> = Vec::new();
        self.more = 0;
        if !alone {
            wanted = family.iter().filter(working).cloned().collect();
            self.more = wanted.len().saturating_sub(MOST);
            wanted.truncate(MOST);
        }
        if wanted.is_empty() {
            wanted.extend(state.shown().cloned());
        }
        let mut old = std::mem::take(&mut self.panes);
        for id in wanted {
            let known = old.iter().position(|pane| pane.agent == id).map(|ix| old.swap_remove(ix));
            let mut pane = known.unwrap_or_else(|| Pane::new(id));
            pane.slot = family.iter().position(|id| *id == pane.agent).unwrap_or_default();
            pane.name = name(state, &pane.agent);
            let working = working(&&pane.agent);
            pane.step = state.store.transcript(&pane.agent).and_then(|known| part_at(known, moment)).map(
                |(message, ix, part)| {
                    let open = message.time.completed.is_none_or(|done| done > moment);
                    step(message, ix, part, moment, working && open)
                },
            );
            self.panes.push(pane);
        }
        for ix in 0..self.panes.len() {
            self.listen(ix, cx);
            self.make(ix, cx);
        }
    }

    /// Reads along with a command that runs now, for as long as the view is on screen.
    fn listen(&mut self, ix: usize, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let api = state.api.clone().filter(|_| state.is_live());
        let Some(pane) = self.panes.get_mut(ix) else { return };
        let shell = pane.step.as_ref().and_then(|step| step.shell.clone());
        let (Some(api), Some(shell)) = (api, shell) else {
            pane.heard = None;
            return;
        };
        if pane.heard.as_ref().is_some_and(|heard| heard.shell == shell) {
            return;
        }
        let (agent, folder) = (pane.agent.clone(), state.directory_of(&pane.agent).unwrap_or_default());
        let named = shell.clone();
        let listen = cx.spawn(async move |this, cx| read_along(this, cx, api, folder, agent, named).await);
        pane.heard = Some(Heard { shell, text: String::new(), _listen: listen });
    }

    /// Adds what a command printed. False when nobody needs to hear more.
    fn hear(&mut self, agent: &Id, shell: &str, more: &str, cx: &mut Context<Self>) -> bool {
        let on_screen = split::shows(self.state.read(cx), self.inside.unwrap_or(Stage::Follow), cx);
        let Some(ix) = self.panes.iter().position(|pane| pane.agent == *agent) else { return false };
        let Some(heard) = self.panes[ix].heard.as_mut().filter(|heard| heard.shell == shell) else { return false };
        if !more.is_empty() {
            heard.text.push_str(more);
            if heard.text.len() > HEARD * 2 {
                let from = heard.text.len() - HEARD;
                let from = heard.text[from..].find('\n').map_or(from, |line| from + line + 1);
                heard.text.drain(..from);
            }
            self.make(ix, cx);
        }
        if !on_screen {
            // Coming back asks again, from the start.
            self.panes[ix].heard = None;
            self.stale = true;
        }
        on_screen
    }

    fn make(&mut self, ix: usize, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let moment = state.moment();
        let Some(pane) = self.panes.get_mut(ix) else { return };
        let Some(step) = pane.step.clone() else {
            pane.page = Page::Nothing;
            return;
        };
        let heard = pane.heard.as_ref().filter(|heard| step.shell.as_ref() == Some(&heard.shell));
        let mark = step.mark ^ heard.map_or(0, |heard| heard.text.len() as u64);
        if pane.load.is_some() || pane.made == mark {
            return;
        }
        let part = state.store.transcript(&pane.agent).and_then(|known| part_at(known, moment));
        let mut raw = part.map_or(Raw::Nothing, |(_, _, part)| raw(part, moment));
        if let (Raw::Command { output, .. }, Some(heard)) = (&mut raw, heard) {
            output.clone_from(&heard.text);
        }
        let (theme, agent) = (cx.theme().highlight_theme.clone(), pane.agent.clone());
        pane.load = Some(cx.spawn(async move |this, cx| {
            let made = cx.background_spawn(async move { page(raw, &theme) }).await;
            this.update(cx, |this, cx| this.fill(&agent, &step, mark, made, cx)).ok();
            cx.background_executor().timer(PACE).await;
            this.update(cx, |this, cx| {
                let Some(ix) = this.panes.iter().position(|pane| pane.agent == agent) else { return };
                this.panes[ix].load = None;
                this.make(ix, cx);
            })
            .ok();
        }));
    }

    fn fill(&mut self, agent: &Id, step: &Step, mark: u64, made: Made, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.iter_mut().find(|pane| pane.agent == *agent) else { return };
        pane.made = mark;
        let empty = match &made {
            Made::Rows(rows) => rows.is_empty(),
            Made::Prose { text, .. } => text.is_empty(),
            Made::Nothing => true,
        };
        // What came before stays until there is something of the new step to see.
        if empty && step.live && !matches!(pane.page, Page::Nothing) {
            return cx.notify();
        }
        let same = pane.shown == step.id;
        // Text that grows is read at its end, unless the reader scrolled up.
        let at_end = !same || pane.list.is_scrolled_to_end().unwrap_or(true);
        let prose_end = !same || pane.prose.max_offset().y + pane.prose.offset().y < px(30.);
        if !same {
            (pane.list, pane.prose) = (UniformListScrollHandle::new(), ScrollHandle::new());
        }
        let grows = step.live || step.kind.is_none_or(|kind| matches!(kind, ToolKind::Shell | ToolKind::Verify));
        pane.page = match made {
            Made::Rows(rows) => {
                match grows {
                    true if at_end => pane.list.scroll_to_bottom(),
                    // The finished change is read from its start.
                    false if !same || at_end => pane.list.scroll_to_item(0, ScrollStrategy::Top),
                    _ => {}
                }
                Page::Rows(Rc::new(rows))
            }
            Made::Prose { text, thought } => {
                if prose_end {
                    pane.prose.scroll_to_bottom();
                }
                Page::Prose { text: text.into(), thought }
            }
            Made::Nothing => Page::Nothing,
        };
        pane.shown = step.id.clone();
        cx.notify();
    }

    fn alone(&self, cx: &App) -> bool {
        self.inside.is_some() || cx.try_global::<Alone>().is_some_and(|alone| alone.0)
    }

    fn only(&mut self, alone: bool, cx: &mut Context<Self>) {
        cx.set_global(Alone(alone));
        self.stale = true;
        cx.notify();
    }

    fn pick(&mut self, agent: Id, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus_on(Some(agent), cx));
        self.only(true, cx);
        if self.inside.is_some() {
            self.state.update(cx, |state, cx| state.show(Stage::Follow, cx));
        }
    }

    /// Moves the time machine to the step before or after the one shown.
    fn walk(&mut self, forward: bool, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(known) = state.shown().and_then(|id| state.store.transcript(id)) else { return };
        let to = next_stop(&stops(known), state.moment(), forward);
        // After the last step comes the present.
        if to.is_some() || forward {
            self.state.update(cx, |state, cx| state.seek(to, cx));
        }
    }

    fn bar(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let alone_now = self.alone(cx);
        let choice = |id: &'static str, label: &'static str, tip: &'static str, alone: bool| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .tooltip(tip)
                .selected(alone_now == alone)
                .on_click(cx.listener(move |this, _, _, cx| this.only(alone, cx)))
        };
        let note = match (self.more, self.state.read(cx).is_live()) {
            (0, true) => SharedString::default(),
            (0, false) => format!("At {}", words::clock(self.state.read(cx).moment())).into(),
            (more, _) => format!("{more} more at work").into(),
        };
        h_flex()
            .h(px(36.))
            .flex_none()
            .px_3()
            .gap_1()
            .border_b_1()
            .border_color(p.line)
            .child(choice("follow-all", "Everyone at work", "Every agent that is working, side by side", false))
            .child(choice("follow-one", "One agent", "Only the agent whose chat is open", true))
            .child(div().flex_1().min_w_0().px_2().truncate().text_xs().text_color(p.muted).child(note))
            .when(alone_now, |bar| {
                let step = |id: &'static str, icon, tip: &'static str, forward| {
                    Button::new(id)
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .tooltip(tip)
                        .on_click(cx.listener(move |this, _, _, cx| this.walk(forward, cx)))
                };
                bar.child(step("follow-back", IconName::ChevronLeft, "The step before", false)).child(step(
                    "follow-on",
                    IconName::ChevronRight,
                    "The step after",
                    true,
                ))
            })
            .into_any_element()
    }

    fn pane(&self, pane: &Pane, p: Palette, motion: bool, cx: &mut Context<Self>) -> AnyElement {
        let step = pane.step.as_ref();
        let color = step.and_then(|step| step.kind).map_or(p.muted, |kind| p.tool(kind));
        let (verb, target) = step.map_or_else(Default::default, |step| (step.verb.clone(), step.target.clone()));
        let failed = step.is_some_and(|step| step.failed);
        let live = step.is_some_and(|step| step.live);
        let agent = pane.agent.clone();
        let label = SharedString::from(format!("{}, {verb} {target}", pane.name));
        let head = h_flex()
            .id(SharedString::from(format!("follow-head-{}", pane.agent)))
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .h(px(32.))
            .flex_none()
            .px_3()
            .gap_2()
            .text_sm()
            .cursor_pointer()
            .hover(|head| head.bg(p.raised))
            .focus_visible(|head| head.bg(p.lifted))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(agent.clone(), cx)))
            .when(self.inside.is_none(), |head| {
                head.child(div().size(px(7.)).flex_none().rounded(px(2.)).bg(agent_color(p, pane.slot)))
                    .child(div().flex_none().max_w(relative(0.4)).truncate().font_medium().child(pane.name.clone()))
            })
            .when(self.inside.is_some(), |head| {
                head.text_xs().tooltip(|window, cx| Tooltip::new("Open in Follow").build(window, cx))
            })
            .child(div().flex_none().text_color(if failed { p.coral } else { color }).child(verb))
            .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(target))
            .when(failed, |head| head.child(div().flex_none().text_xs().text_color(p.coral).child("Failed")))
            .when(live, |head| head.child(div().size(px(6.)).flex_none().rounded_full().bg(p.lime)));
        let before = step.is_some_and(|step| step.id != pane.shown && pane.made != 0 && pane.load.is_none());
        let body = self.body(pane, live && step.is_some_and(|step| step.id == pane.shown), p, cx);
        // Edge of the tool's colour, so that a change of step is noticed from the corner of the eye.
        let edge = div().h(px(2.)).w_full().flex_none().bg(if live { color } else { p.line });
        let body = div().size_full().when(before, |old| old.opacity(0.45)).child(body);
        let body = div().relative().flex_1().min_h_0().w_full().overflow_hidden().child(body);
        let body = if motion && !pane.shown.is_empty() {
            let name = SharedString::from(format!("follow-in-{}", pane.shown));
            body.with_animation(name, Animation::new(Duration::from_millis(160)), |body, along| {
                let left = (1.0 - along).powi(3);
                body.opacity(1.0 - left).top(px(10.0 * left))
            })
            .into_any_element()
        } else {
            body.into_any_element()
        };
        v_flex().size_full().min_w_0().overflow_hidden().bg(p.bg).child(head).child(edge).child(body).into_any_element()
    }

    fn body(&self, pane: &Pane, live: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("follow-{what}-{}", pane.agent));
        match &pane.page {
            Page::Rows(rows) if !rows.is_empty() => {
                let (count, rows) = (rows.len(), rows.clone());
                let numbered = rows.iter().rev().find_map(|row| row.number);
                let gutter = numbered.map_or(0.0, |last| 16.0 + 7.6 * (last.max(10).ilog10() + 1) as f32);
                uniform_list(id("rows"), count, move |range, _, _| {
                    range
                        .filter_map(|ix| {
                            let row = rows.get(ix)?;
                            Some(line(row, gutter, live && ix + 1 == count, p))
                        })
                        .collect()
                })
                .track_scroll(&pane.list)
                .size_full()
                .py_1()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(px(if self.inside.is_some() { 11.5 } else { 12.5 }))
                .into_any_element()
            }
            Page::Prose { text, thought } => div()
                .id(id("prose"))
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&pane.prose)
                .px_4()
                .py_3()
                .text_sm()
                .when(self.inside.is_some(), |prose| prose.px_3().py_2().text_xs())
                .line_height(relative(1.6))
                .when(*thought, |prose| prose.text_color(p.muted))
                .child(div().max_w(px(760.)).child({
                    let motion = Settings::get(cx).effects.motion;
                    TextView::markdown(id("text"), text.clone()).stream_fade(motion)
                }))
                .into_any_element(),
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(p.faint)
                .child(match (&pane.step, live) {
                    (None, _) => "Has not done anything yet",
                    (Some(_), true) => "Waiting for the result",
                    (Some(_), false) => "Nothing to show for this step",
                })
                .into_any_element(),
        }
    }
}

impl Render for FollowView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.stale) {
            self.refresh(cx);
        }
        let p = Palette::of(cx);
        let motion = Settings::get(cx).effects.motion;
        let columns = columns(self.panes.len(), self.room.get());
        let room = self.room.clone();
        let measure = canvas(
            move |bounds, window, _| {
                let now = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                if room.replace(now) != now {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let mut rows = v_flex().relative().flex_1().min_h_0().w_full().child(measure);
        for (ix, row) in self.panes.chunks(columns).enumerate() {
            let cells = row.iter().enumerate().map(|(at, pane)| {
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(at > 0, |cell| cell.border_l_1().border_color(p.line))
                    .child(self.pane(pane, p, motion, cx))
            });
            let cells: Vec<_> = cells.collect();
            rows = rows.child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_stretch()
                    .when(ix > 0, |row| row.border_t_1().border_color(p.line))
                    .children(cells),
            );
        }
        if self.panes.is_empty() {
            rows = rows.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Open a session to follow its agents."),
            );
        }
        v_flex()
            .id("follow")
            .size_full()
            .text_color(p.text)
            .when(self.inside.is_none(), |page| page.child(self.bar(p, cx)))
            .child(rows)
    }
}

impl Pane {
    fn new(agent: Id) -> Self {
        Self {
            agent,
            name: SharedString::default(),
            slot: 0,
            step: None,
            made: 0,
            page: Page::Nothing,
            shown: SharedString::default(),
            heard: None,
            list: UniformListScrollHandle::new(),
            prose: ScrollHandle::new(),
            load: None,
        }
    }
}

fn name(state: &AppState, id: &Id) -> SharedString {
    if state.active.as_ref() == Some(id) {
        return "Lead".into();
    }
    let info = state.store.session(id).map(|session| &session.info);
    let named = info.and_then(|info| info.title.clone().filter(|title| !title.trim().is_empty()));
    let named = named.or_else(|| info?.agent.clone().filter(|agent| !agent.is_empty()));
    words::capital(named.as_deref().unwrap_or("Agent")).into()
}

/// How many panes stand side by side, so that each stays wide enough for code.
fn columns(panes: usize, (width, height): (f32, f32)) -> usize {
    let fits = ((width / 340.0) as usize).max(1);
    match panes {
        0 | 1 => 1,
        2 if width < height * 1.1 => 1,
        2..=4 => fits.min(2),
        _ => fits.min(3),
    }
}

fn line(row: &Row, gutter: f32, typing: bool, p: Palette) -> AnyElement {
    let (back, sign) = match row.sign {
        Sign::Added => (Some(p.added), "+"),
        Sign::Removed => (Some(p.removed), "−"),
        Sign::Command => (Some(p.raised), "$"),
        Sign::Same | Sign::Gap => (None, ""),
    };
    let sign_color = match row.sign {
        Sign::Added => p.leaf,
        Sign::Removed => p.coral,
        _ => p.faint,
    };
    h_flex()
        .h(px(ROW))
        .w_full()
        .when_some(back, |line, back| line.bg(back))
        .when(gutter > 0.0, |line| {
            let number = row.number.map(|number| number.to_string()).unwrap_or_default();
            line.child(div().w(px(gutter)).flex_none().text_right().text_color(p.faint).child(number))
        })
        .child(div().w(px(24.)).flex_none().text_center().text_color(sign_color).child(sign))
        .child(
            div()
                .whitespace_nowrap()
                .when(row.sign == Sign::Gap, |text| text.text_color(p.faint))
                .child(StyledText::new(row.line.text.clone()).with_highlights(row.line.colours.clone())),
        )
        .when(typing, |line| line.child(div().w(px(7.)).h(px(14.)).flex_none().bg(p.text)))
        .into_any_element()
}

/// When a part began. Text has no time of its own.
fn began(part: &Part) -> Option<Millis> {
    match part {
        Part::Tool(tool) => Some(tool.time.created),
        Part::Reasoning { time, .. } => time.map(|time| time.created),
        _ => None,
    }
}

/// The newest thing an agent had begun at `moment`.
fn part_at(known: &Transcript, moment: Millis) -> Option<(&Message, usize, &Part)> {
    let past = known.messages.iter().rev().filter(|message| message.time.created <= moment);
    past.filter_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => Some((message, &assistant.content)),
        _ => None,
    })
    .find_map(|(message, content)| {
        let begun = content.iter().take_while(|part| began(part).is_none_or(|at| at <= moment)).enumerate();
        let shows = |part: &Part| match part {
            Part::Text { text } | Part::Reasoning { text, .. } => !text.trim().is_empty(),
            Part::Tool(_) => true,
            _ => false,
        };
        begun.filter(|(_, part)| shows(part)).last().map(|(ix, part)| (message, ix, part))
    })
}

/// For each thing an agent did, when it began and the best moment to see it: with its result, but
/// before the next thing begins.
fn stops(known: &Transcript) -> Vec<(Millis, Millis)> {
    let contents = known.messages.iter().filter_map(|message| match &message.body {
        MessageBody::Assistant(assistant) => Some(&assistant.content),
        _ => None,
    });
    let done = |part: &Part| match part {
        Part::Tool(tool) => tool.time.completed,
        Part::Reasoning { time, .. } => time.and_then(|time| time.completed),
        _ => None,
    };
    let parts: Vec<_> = contents.flatten().filter_map(|part| Some((began(part)?, done(part)))).collect();
    let mut stops = Vec::with_capacity(parts.len());
    for (ix, &(began, done)) in parts.iter().enumerate() {
        let next = parts.get(ix + 1).map_or(f64::MAX, |next| next.0);
        // Of things begun together only the last can be seen.
        if next > began {
            stops.push((began, done.unwrap_or(began).min(next - 1.0).max(began)));
        }
    }
    stops
}

fn next_stop(stops: &[(Millis, Millis)], moment: Millis, forward: bool) -> Option<Millis> {
    let next = stops.partition_point(|(began, _)| *began <= moment);
    let ix = if forward { next } else { next.checked_sub(2)? };
    stops.get(ix).map(|stop| stop.1)
}

/// Asks for what a command printed, again and again, until it ends or nobody looks.
async fn read_along(
    this: WeakEntity<FollowView>,
    cx: &mut AsyncApp,
    api: Api,
    folder: String,
    agent: Id,
    shell: String,
) {
    let mut from = 0;
    loop {
        // An ended command has no page any more. Its output is in the store by then.
        let Ok(page) = api.shell_output(&folder, &shell, from).await else { return };
        let left = page.size.saturating_sub(page.cursor);
        from = if left > HEARD as u64 { page.size - HEARD as u64 } else { page.cursor };
        let on = this.update(cx, |this, cx| this.hear(&agent, &shell, &page.output, cx));
        if !on.unwrap_or(false) {
            return;
        }
        if left == 0 {
            cx.background_executor().timer(LISTEN).await;
        }
    }
}

fn step(message: &Message, ix: usize, part: &Part, moment: Millis, working: bool) -> Step {
    let id = SharedString::from(format!("{}:{ix}", message.id));
    let mut mark = FxHasher::default();
    id.hash(&mut mark);
    match part {
        Part::Tool(tool) => {
            let live = tool.state.is_live() || tool.time.completed.is_some_and(|done| done > moment);
            let streamed;
            let input = match &tool.state {
                ToolState::Streaming { input } => {
                    // Files are named before their text, so the name is known early.
                    let path =
                        ["path", "filePath", "command"].iter().find_map(|key| Some((*key, partial(input, key)?)));
                    streamed = path.map(|(key, text)| serde_json::json!({ key: text }));
                    streamed.as_ref()
                }
                state => state.input(),
            };
            let (verb, mut target) = words::describe(&tool.name, input, live);
            if target.is_empty() && !live {
                target = words::changed(tool.state.metadata());
            }
            let size = match &tool.state {
                ToolState::Streaming { input } => input.len(),
                ToolState::Running { .. } => usize::MAX,
                state => state.text().len(),
            };
            (live, size).hash(&mut mark);
            Step {
                id,
                kind: Some(ToolKind::of(&tool.name)),
                verb: verb.into(),
                target: target.into(),
                live,
                failed: !live && matches!(tool.state, ToolState::Error { .. }),
                shell: match &tool.state {
                    ToolState::Running { metadata, .. } => metadata.get("shellID").and_then(Value::as_str),
                    _ => None,
                }
                .map(str::to_owned),
                mark: mark.finish(),
            }
        }
        Part::Text { text } | Part::Reasoning { text, .. } => {
            text.len().hash(&mut mark);
            let thought = matches!(part, Part::Reasoning { .. });
            let verb = match (thought, working) {
                (true, true) => "Thinking",
                (true, false) => "Thought",
                (false, true) => "Writing",
                (false, false) => "Wrote",
            };
            Step {
                id,
                kind: None,
                verb: verb.into(),
                target: SharedString::default(),
                live: working,
                failed: false,
                shell: None,
                mark: mark.finish(),
            }
        }
        _ => Step {
            id,
            kind: None,
            verb: SharedString::default(),
            target: SharedString::default(),
            live: false,
            failed: false,
            shell: None,
            mark: mark.finish(),
        },
    }
}

/// Copies what a page needs. Output that came after `moment` stays out.
fn raw(part: &Part, moment: Millis) -> Raw {
    let tool = match part {
        Part::Tool(tool) => tool,
        Part::Text { text } => return Raw::Prose { text: text.clone(), thought: false },
        Part::Reasoning { text, .. } => return Raw::Prose { text: text.clone(), thought: true },
        _ => return Raw::Nothing,
    };
    let field = |keys: &[&str]| -> Option<String> {
        match &tool.state {
            ToolState::Streaming { input } => keys.iter().find_map(|key| partial(input, key)),
            state => keys.iter().find_map(|key| state.input()?.get(key)?.as_str().map(str::to_owned)),
        }
    };
    let early = tool.time.completed.is_some_and(|done| done > moment);
    let output = || match &tool.state {
        _ if early => String::new(),
        ToolState::Error { error, .. } => format!("{}\n{}", tool.state.text(), error.message).trim().to_owned(),
        state => state.text(),
    };
    let path = field(&["path", "filePath", "file_path", "file"]).unwrap_or_default();
    match ToolKind::of(&tool.name) {
        ToolKind::Read => Raw::Read { path, text: output() },
        ToolKind::Edit if matches!(tool.state, ToolState::Error { .. }) && !early => Raw::Plain(output()),
        ToolKind::Edit => {
            let metadata = tool.state.metadata().filter(|_| !early);
            let ready = tool.state.input().and_then(|input| diff_text(Some(input), metadata));
            let signed = |text: Option<String>, sign: char| {
                text.iter().flat_map(|text| text.lines()).map(|line| format!("{sign}{line}\n")).collect::<String>()
            };
            let diff = ready.or_else(|| field(&["patchText"]).map(|patch| own_patch(&patch))).unwrap_or_else(|| {
                let removed = signed(field(&["oldString", "oldText"]), '-');
                removed + &signed(field(&["newString", "newText", "content"]), '+')
            });
            let named = |file: &Value| file.get("file").and_then(Value::as_str).map(str::to_owned);
            let first = || metadata?.get("files")?.as_array()?.first().and_then(named);
            let patched = || field(&["patchText"])?.lines().find_map(patched_file);
            let path = Some(path).filter(|path| !path.is_empty()).or_else(first).or_else(patched);
            Raw::Change { path: path.unwrap_or_default(), diff }
        }
        // The task is what there is to read until the agent answers.
        ToolKind::Agent => match output() {
            answer if answer.trim().is_empty() => {
                Raw::Prose { text: field(&["prompt", "description"]).unwrap_or_default(), thought: false }
            }
            answer => Raw::Prose { text: answer, thought: false },
        },
        ToolKind::Shell | ToolKind::Verify => {
            Raw::Command { command: field(&["command", "code"]).unwrap_or_default(), output: output() }
        }
        _ => Raw::Plain(output()),
    }
}

/// The file a line of a patch in the agents' own format names.
fn patched_file(line: &str) -> Option<String> {
    let named = line.strip_prefix("*** Update File: ").or_else(|| line.strip_prefix("*** Add File: "));
    named.map(|path| path.trim().to_owned())
}

/// A patch in the agents' own format as a diff: its marks for files become gaps.
fn own_patch(patch: &str) -> String {
    let lines = patch.lines().filter(|line| !line.starts_with("*** Begin") && !line.starts_with("*** End"));
    lines
        .map(|line| match line.strip_prefix("*** ") {
            Some(mark) => format!("@@ {mark}\n"),
            None => format!("{line}\n"),
        })
        .collect()
}

/// A text field of a JSON object that is still being written, as far as it goes. None before it begins.
fn partial(json: &str, key: &str) -> Option<String> {
    let quoted = format!("\"{key}\"");
    let after = json.match_indices(&quoted).find_map(|(at, _)| {
        // Inside another text the quotes would be escaped.
        let rest = json[at + quoted.len()..].trim_start().strip_prefix(':')?.trim_start();
        (!json[..at].ends_with('\\')).then(|| rest.strip_prefix('"')).flatten()
    })?;
    let mut text = String::with_capacity(after.len());
    let mut chars = after.chars();
    while let Some(next) = chars.next() {
        match next {
            '"' => break,
            '\\' => match chars.next() {
                Some('n') => text.push('\n'),
                Some('t') => text.push('\t'),
                Some('r') => {}
                Some('b' | 'f') => {}
                Some('u') => {
                    let code: String = chars.by_ref().take(4).collect();
                    if code.len() < 4 {
                        break;
                    }
                    text.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
                }
                Some(other) => text.push(other),
                None => break,
            },
            other => text.push(other),
        }
    }
    Some(text)
}

fn page(raw: Raw, theme: &HighlightTheme) -> Made {
    match raw {
        Raw::Nothing => Made::Nothing,
        Raw::Prose { text, thought } => Made::Prose { text, thought },
        Raw::Plain(text) => Made::Rows(plain(&text, Sign::Same, LONGEST)),
        Raw::Command { command, output } => {
            let output = without_escapes(&output);
            let skipped = output.lines().count().saturating_sub(LONGEST);
            let last = output.lines().skip(skipped);
            let row = |line| Row { number: None, sign: Sign::Same, line: look::plain(line) };
            let mut rows = plain(&command, Sign::Command, LONGEST);
            rows.extend(last.map(row));
            Made::Rows(rows)
        }
        Raw::Read { path, text } => {
            let numbered = numbered(&text);
            let code: String = numbered.iter().flat_map(|(_, line)| [line, "\n"]).collect();
            let lines = look::coloured(&path, &code, theme);
            let row = |((number, _), line)| Row { number, sign: Sign::Same, line };
            Made::Rows(numbered.into_iter().zip(lines).map(row).collect())
        }
        Raw::Change { path, diff } => Made::Rows(changed(&path, &diff, theme)),
    }
}

fn plain(text: &str, sign: Sign, most: usize) -> Vec<Row> {
    text.lines().take(most).map(|line| Row { number: None, sign, line: look::plain(line) }).collect()
}

/// The lines of a file as a tool gave them to the agent, with the numbers it put in front taken off.
fn numbered(text: &str) -> Vec<(Option<u32>, &str)> {
    let mut last = 0;
    let lines = text.lines().take(LONGEST).map(|line| {
        let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let Ok(number) = line[..digits].parse::<u32>() else { return (None, line) };
        let rest = &line[digits..];
        let code = rest.strip_prefix(": ").or_else(|| rest.strip_prefix(':')).or_else(|| rest.strip_prefix(' '));
        match code {
            Some(code) if number > last => {
                last = number;
                (Some(number), code)
            }
            _ => (None, line),
        }
    });
    lines.collect()
}

/// A diff as rows in the colours of its language, numbered as the lines are after the change.
fn changed(path: &str, diff: &str, theme: &HighlightTheme) -> Vec<Row> {
    let lines: Vec<&str> = diff_lines(diff).into_iter().take(LONGEST).collect();
    let code: String = lines
        .iter()
        .flat_map(|line| [if line.starts_with("@@") { "" } else { line.get(1..).unwrap_or_default() }, "\n"])
        .collect();
    let mut number = None;
    let rows = lines.iter().zip(look::coloured(path, &code, theme)).map(|(line, code)| {
        let sign = match line.as_bytes().first() {
            Some(b'+') => Sign::Added,
            Some(b'-') => Sign::Removed,
            Some(b'@') => Sign::Gap,
            _ => Sign::Same,
        };
        if sign == Sign::Gap {
            let from = line.split('+').nth(1).and_then(|part| part.split([',', ' ']).next()?.parse::<u32>().ok());
            number = from;
            let title = line.trim_start_matches('@').trim();
            let title = if from.is_some() { title.split("@@").nth(1).unwrap_or_default().trim() } else { title };
            return Row { number: None, sign, line: look::plain(title) };
        }
        let here = number.filter(|_| sign != Sign::Removed);
        if here.is_some() {
            number = here.map(|here| here + 1);
        }
        Row { number: here, sign, line: code }
    });
    let mut rows: Vec<Row> = rows.collect();
    // An unnamed gap says nothing above the first line, and between two parts only that lines are missing.
    if rows.first().is_some_and(|row| row.sign == Sign::Gap && row.line.text.is_empty()) {
        rows.remove(0);
    }
    for row in rows.iter_mut().filter(|row| row.sign == Sign::Gap && row.line.text.is_empty()) {
        row.line = look::plain("⋯");
    }
    rows
}

/// Output without the codes a terminal reads as colours.
fn without_escapes(text: &str) -> String {
    let mut parts = text.split('\u{1b}');
    let mut clean = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.strip_prefix('[').map_or(part, |codes| {
            let end = codes.find(|c: char| ('@'..='~').contains(&c)).map_or(codes.len(), |end| end + 1);
            &codes[end..]
        });
        clean.push_str(rest);
    }
    clean
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tool(name: &str, state: ToolState, created: f64, completed: Option<f64>) -> Part {
        let time = PartTime { created, ran: None, completed };
        Part::Tool(Box::new(ToolPart { id: "c".into(), name: name.into(), state, time }))
    }

    fn done(input: Value, output: &str) -> ToolState {
        let content = vec![ToolContent::Text { text: output.into() }];
        ToolState::Completed { input, content, metadata: Value::Null }
    }

    fn said(id: &str, created: f64, content: Vec<Part>) -> Message {
        Message {
            id: id.into(),
            time: MessageTime { created, ..Default::default() },
            body: MessageBody::Assistant(Assistant { content, ..Default::default() }),
        }
    }

    fn rows(raw: Raw) -> Vec<(Option<u32>, Sign, String)> {
        let Made::Rows(rows) = page(raw, &HighlightTheme::default_dark()) else { panic!("not rows") };
        rows.into_iter().map(|row| (row.number, row.sign, row.line.text.to_string())).collect()
    }

    #[test]
    fn code_shows_while_it_is_typed() {
        let typed = r#"{"path":"a.rs","content":"fn main() {\n\tsay(\"\u0068i\");\n}\nlet x = \"#;
        assert_eq!(partial(typed, "path").as_deref(), Some("a.rs"));
        assert_eq!(partial(typed, "content").as_deref(), Some("fn main() {\n\tsay(\"hi\");\n}\nlet x = "));
        assert_eq!(partial(typed, "newString"), None);
        assert_eq!(partial(r#"{"path": "a\"content\": \"b", "content": "c"#, "content").as_deref(), Some("c"));
        assert_eq!(partial(r#"{"content""#, "content"), None);
        assert_eq!(partial(r#"{"content":"\u00"#, "content").as_deref(), Some(""));

        let part = tool(
            "edit",
            ToolState::Streaming { input: r#"{"path":"a.rs","oldString":"a","newString":"b\nc"#.into() },
            1.0,
            None,
        );
        let Raw::Change { path, diff } = raw(&part, 5.0) else { panic!("not a change") };
        assert_eq!((path.as_str(), diff.as_str()), ("a.rs", "-a\n+b\n+c\n"));
        let message = said("m", 1.0, vec![]);
        let step = step(&message, 0, &part, 5.0, true);
        assert!(step.live && step.verb == "Editing" && step.target == "a.rs", "{step:?}");
    }

    #[test]
    fn a_moment_shows_what_was_in_hand_then() {
        let read = tool("read", done(json!({"path": "a.rs"}), "1: one\n2: two"), 10.0, Some(20.0));
        let shell = tool("shell", done(json!({"command": "ls"}), "a.rs"), 30.0, Some(60.0));
        let messages = vec![said("m1", 5.0, vec![Part::Text { text: "Hello".into() }, read, shell])];
        let mut known = Transcript::default();
        known.messages.extend(messages);
        let at = |moment| {
            part_at(&known, moment)
                .map(|(message, ix, part)| (step(message, ix, part, moment, true), raw(part, moment)))
        };
        assert!(at(1.0).is_none());
        assert_eq!(at(6.0).map(|(step, _)| step.verb.to_string()).as_deref(), Some("Writing"));
        let (step, shown) = at(15.0).expect("a step");
        assert!(step.live);
        assert_eq!(shown, Raw::Read { path: "a.rs".into(), text: String::new() }, "its text came later");
        let (step, shown) = at(40.0).expect("a step");
        assert_eq!((step.verb.as_ref(), step.target.as_ref()), ("Running", "ls"));
        assert_eq!(shown, Raw::Command { command: "ls".into(), output: String::new() });
        let (step, shown) = at(70.0).expect("a step");
        assert!(!step.live);
        assert_eq!(shown, Raw::Command { command: "ls".into(), output: "a.rs".into() });

        let stops = stops(&known);
        assert_eq!(stops, [(10.0, 20.0), (30.0, 60.0)], "each is seen with its result");
        assert_eq!(next_stop(&stops, 70.0, false), Some(20.0));
        assert_eq!(next_stop(&stops, 20.0, false), None);
        assert_eq!(next_stop(&stops, 20.0, true), Some(60.0));
        assert_eq!(next_stop(&stops, 60.0, true), None);
    }

    #[test]
    fn files_keep_the_numbers_the_agent_saw() {
        let text = "a.rs\n18: fn a() {\n19: \n20:     2: b\n[more]";
        let expected =
            [(None, "a.rs"), (Some(18), "fn a() {"), (Some(19), ""), (Some(20), "    2: b"), (None, "[more]")];
        assert_eq!(numbered(text), expected);
        let shown = rows(Raw::Read { path: "a.rs".into(), text: text.into() });
        assert_eq!(shown[3], (Some(20), Sign::Same, "    2: b".to_owned()));
    }

    #[test]
    fn changes_are_numbered_as_the_file_is_after_them() {
        let diff = "--- a.rs\n+++ a.rs\n@@ -4,3 +4,3 @@ fn a()\n one\n-two\n+TWO\n three\n";
        let expected = [
            (None, Sign::Gap, "fn a()"),
            (Some(4), Sign::Same, "one"),
            (None, Sign::Removed, "two"),
            (Some(5), Sign::Added, "TWO"),
            (Some(6), Sign::Same, "three"),
        ];
        let shown = rows(Raw::Change { path: "a.rs".into(), diff: diff.into() });
        assert_eq!(shown.len(), expected.len());
        for (shown, expected) in shown.iter().zip(expected) {
            assert_eq!((shown.0, shown.1, shown.2.as_str()), expected);
        }

        let two = "@@ -1 +1 @@\n-a\n+b\n@@ -9 +9 @@\n-c\n+d";
        let shown = rows(Raw::Change { path: "a.rs".into(), diff: two.into() });
        let texts: Vec<_> = shown.iter().map(|row| row.2.as_str()).collect();
        assert_eq!(texts, ["a", "b", "⋯", "c", "d"]);

        let patch = "*** Begin Patch\n*** Update File: src/b.rs\n@@ fn b()\n-x\n+y\n*** End Patch";
        let part = tool("patch", done(json!({"patchText": patch}), "ok"), 1.0, Some(2.0));
        let Raw::Change { path, diff } = raw(&part, 5.0) else { panic!("not a change") };
        assert_eq!(path, "src/b.rs");
        assert_eq!(diff, "@@ Update File: src/b.rs\n@@ fn b()\n-x\n+y\n");
    }

    #[test]
    fn a_command_shows_its_output_without_colour_codes() {
        let raw = Raw::Command { command: "bun test".into(), output: "\u{1b}[32mok\u{1b}[0m 3\nend\u{1b}[".into() };
        let shown = rows(raw);
        assert_eq!(shown[0], (None, Sign::Command, "bun test".to_owned()));
        assert_eq!((shown[1].2.as_str(), shown[2].2.as_str()), ("ok 3", "end"));
    }

    #[test]
    fn panes_stay_wide_enough_for_code() {
        assert_eq!(columns(1, (1400.0, 800.0)), 1);
        assert_eq!(columns(2, (900.0, 600.0)), 2);
        assert_eq!(columns(2, (600.0, 900.0)), 1);
        assert_eq!(columns(5, (1200.0, 700.0)), 3);
        assert_eq!(columns(6, (300.0, 700.0)), 1);
    }
}
