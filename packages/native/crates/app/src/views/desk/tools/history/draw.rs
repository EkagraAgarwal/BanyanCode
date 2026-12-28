//! What the history of a file looks like.

use std::ops::Range;

use banyan_client::Millis;
use banyan_client::change::{ChangeLine, FileChange, LineKind};
use banyan_client::read::history::{self, Entry};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Hsla, Role, ScrollEvent, SharedString, Stateful, Window, canvas, div, px,
    uniform_list,
};

use super::{By, Detail, DetailLine, History, Page, Row};
use crate::settings::Settings;
use crate::state::now;
use crate::theme::Palette;
use crate::views::desk::parts::{self, message, plural};

pub(super) const AUTHOR_COLOURS: usize = 6;
const PICKER: f32 = 190.0;
/// Below this width of the tool, the file list only shows when asked for.
const PICKER_FROM: f32 = 640.0;
const NAMES: f32 = 196.0;
/// Below this width of the code, names stand above their lines instead of beside them.
const NAMES_FROM: f32 = 480.0;
const ROW: f32 = 26.0;

fn author_colour(slot: usize, p: Palette) -> Hsla {
    [p.violet, p.amber, p.sky, p.coral, p.bark, p.leaf][slot % AUTHOR_COLOURS]
}

fn age_colour(step: usize, p: Palette) -> Hsla {
    p.text.opacity([0.85, 0.5, 0.26, 0.1][step.min(3)])
}

/// "just now", "5m ago", "3h ago", "12d ago", "4mo ago", "2y ago".
fn ago(then: Millis, now: Millis) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    let days = minutes / 1440;
    match minutes {
        0 => "just now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ if days < 60 => format!("{days}d ago"),
        _ if days < 730 => format!("{}mo ago", days / 30),
        _ => format!("{}y ago", days / 365),
    }
}

fn hint<E: StatefulInteractiveElement>(element: E, text: impl Into<SharedString>) -> E {
    let text: SharedString = text.into();
    element.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
}

fn square(tone: Hsla) -> Div {
    div().flex_none().size(px(8.)).rounded(px(2.)).bg(tone)
}

/// A line in the file list.
enum Pick<'a> {
    Title(&'static str),
    Changed(&'a FileChange),
    Plain(&'a str),
}

impl Page {
    fn author_tone(&self, author: &str, p: Palette) -> Hsla {
        let slot = self.authors.iter().position(|name| name == author).and_then(|ix| self.slots.get(ix));
        slot.map_or(p.muted, |&slot| author_colour(slot, p))
    }

    fn tone(&self, by: By, p: Palette) -> Hsla {
        match by {
            By::Commit(ix) => self.blame.commits.get(ix).map_or(p.muted, |commit| self.author_tone(&commit.author, p)),
            By::Agent(_) | By::Unfound => p.lime,
        }
    }
}

/// The words of one block of lines.
struct Names {
    name: SharedString,
    detail: SharedString,
    when: SharedString,
    /// The whole story, shown on hover.
    tip: SharedString,
}

impl History {
    /// Whether names have room beside the code.
    pub(super) fn beside(&self) -> bool {
        self.code_width() >= NAMES_FROM
    }

    fn has_picker(&self) -> bool {
        self.width >= PICKER_FROM
    }

    fn code_width(&self) -> f32 {
        self.width - if self.has_picker() { PICKER } else { 0.0 }
    }

    fn names(&self, page: &Page, block: &Range<usize>, now: Millis, cx: &App) -> Names {
        let lines = plural(block.len(), "line");
        match page.by.get(block.start) {
            Some(By::Commit(ix)) => {
                let commit = page.blame.commits.get(*ix).cloned().unwrap_or_default();
                let when = ago(commit.at, now);
                let short = commit.id.get(..7).unwrap_or(&commit.id).to_owned();
                Names {
                    tip: format!("{}, {when}: {}\n{lines} from commit {short}", commit.author, commit.subject).into(),
                    name: commit.author.into(),
                    detail: commit.subject.into(),
                    when: when.trim_end_matches(" ago").to_owned().into(),
                }
            }
            Some(By::Agent(ix)) => {
                let (title, agent) = page.sessions.get(*ix).map(|id| self.agent(id, cx)).unwrap_or_default();
                let found = page.found.get(block.start).copied().flatten();
                let at = found.and_then(|found| page.edits.get(found.edit)).map_or(now, |edit| edit.at);
                let when = ago(at, now);
                let who = if agent.is_empty() { title.clone() } else { format!("{title} ({agent})") };
                let what = match found {
                    Some(found) if found.part => "wrote a part of this line",
                    _ if block.len() == 1 => "wrote this exact line",
                    _ => "wrote these exact lines",
                };
                Names {
                    tip: format!("{who} {what} into this file {when}. Not committed yet. Click to see its chat.")
                        .into(),
                    name: title.into(),
                    detail: "Not committed".into(),
                    when: when.trim_end_matches(" ago").to_owned().into(),
                }
            }
            _ => {
                let session = self.state.read(cx).active.is_some();
                let detail = if session { "Not found in this session" } else { "No session is open" };
                let tip = if session {
                    format!("{lines} not committed, not found in this session.\n{}", self.why_missing(cx))
                } else {
                    format!("{lines} not committed. Open a session to see whether its agents wrote them.")
                };
                Names { name: "Not committed".into(), detail: detail.into(), when: "".into(), tip: tip.into() }
            }
        }
    }

    fn why_missing(&self, cx: &App) -> &'static str {
        if self.unread(cx) {
            return "Some steps of this session are not loaded, so its edits may be among those.";
        }
        "A person, a command or another session may have written them, or they were changed since."
    }

    /// Whether the open session has steps that this app has not loaded.
    fn unread(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.demo.is_none()
            && state.family().iter().any(|id| {
                state.store.transcript(id).is_none_or(|transcript| !transcript.loaded || transcript.older.is_some())
            })
    }

    /// A session's title, and the agent that runs in it.
    fn agent(&self, id: &str, cx: &App) -> (String, String) {
        let Some(session) = self.state.read(cx).store.session(id) else { return ("An agent".into(), String::new()) };
        let agent = session.info.agent.clone().unwrap_or_default();
        match session.info.title.clone().filter(|title| !title.is_empty()) {
            Some(title) => (title, agent),
            None if agent.is_empty() => ("An agent".into(), agent),
            None => (agent, String::new()),
        }
    }

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let path = self.path.clone().unwrap_or_default();
        let (folder, name) = path.rsplit_once('/').map_or(("", path.as_str()), |(folder, name)| (folder, name));
        let head = h_flex()
            .gap_2()
            .min_w_0()
            .when(!self.has_picker(), |head| {
                head.child(
                    Button::new("history-files")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Folder)
                        .selected(self.picking)
                        .tooltip("Pick another file")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.picking = !this.picking;
                            cx.notify();
                        })),
                )
            })
            .child(div().text_sm().min_w_0().truncate().child(SharedString::from(name.to_owned())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.faint)
                    .child(SharedString::from(folder.to_owned())),
            );
        v_flex().flex_none().gap(px(6.)).px_3().py_2().border_b_1().border_color(p.line).child(head).children(
            self.page.as_ref().filter(|page| !page.blame.lines.is_empty()).map(|page| self.summary(page, p, cx)),
        )
    }

    /// Who wrote how much, as a bar and in words.
    fn summary(&self, page: &Page, p: Palette, cx: &App) -> Div {
        let tone = |author: &Option<String>| author.as_deref().map_or(p.lime, |author| page.author_tone(author, p));
        let bar = h_flex().w_full().h(px(6.)).gap(px(1.)).children(page.shares.iter().map(|share| {
            let part = share.lines as f32 / page.blame.lines.len() as f32;
            div().h_full().min_w(px(2.)).flex_basis(gpui_kit::relative(part)).flex_shrink(1.).bg(tone(&share.author))
        }));
        let words = page.shares.iter().map(|share| {
            let name = share.author.clone().unwrap_or_else(|| "Not committed".into());
            let percent = if share.percent == 0 { "<1%".to_owned() } else { format!("{}%", share.percent) };
            h_flex()
                .gap(px(5.))
                .min_w_0()
                .child(square(tone(&share.author)))
                .child(div().min_w_0().truncate().child(SharedString::from(name)))
                .child(div().flex_none().text_color(p.muted).child(percent))
        });
        let ages = ["a day", "a week", "a month", "older"].into_iter().enumerate();
        let legend = h_flex().id("history-ages").gap(px(6.)).flex_none().text_color(p.faint).child("Age").children(
            ages.map(|(step, label)| {
                h_flex().gap(px(4.)).child(div().w(px(3.)).h(px(10.)).bg(age_colour(step, p))).child(label)
            }),
        );
        let legend = hint(legend, "The strip beside each line shows how long ago it was written");
        v_flex()
            .gap(px(6.))
            .text_xs()
            .child(bar)
            .child(
                h_flex()
                    .gap_x_3()
                    .gap_y_1()
                    .flex_wrap()
                    .children(words)
                    .when(self.width >= 460.0, |line| line.child(div().flex_1()).child(legend)),
            )
            .children(self.matched(page, cx).map(|words| div().text_color(p.muted).child(words)))
    }

    /// "19 lines are not committed. Agents of this session wrote 4 of them."
    fn matched(&self, page: &Page, cx: &App) -> Option<SharedString> {
        let fresh = page.by.iter().filter(|by| !matches!(by, By::Commit(_))).count();
        if fresh == 0 {
            return None;
        }
        let lines = if fresh == 1 { "1 line is".to_owned() } else { format!("{fresh} lines are") };
        if self.state.read(cx).active.is_none() {
            return Some(format!("{lines} not committed. Open a session to see whether its agents wrote them.").into());
        }
        let known = page.by.iter().filter(|by| matches!(by, By::Agent(_))).count();
        let found = match known {
            0 => "None of that was found in the edits of this session.".to_owned(),
            _ if known == fresh => "This session wrote all of that.".to_owned(),
            _ => format!("{known} of {fresh} were found in the edits of this session."),
        };
        let gap = if known < fresh && self.unread(cx) { " Not all of its steps are loaded." } else { "" };
        Some(format!("{lines} not committed. {found}{gap}").into())
    }

    /// Says that the file shown is not the one on disk, and leads back.
    fn banner(&self, page: &Page, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let at = page.before?;
        let step = page.steps.get(at)?;
        let fresh = page.steps.first().is_some_and(|step| step.entry.is_none());
        let words = match &step.entry {
            None if page.gone => "This file is deleted on disk. You see it as last committed.".to_owned(),
            None => "The file as last committed, without the changes on disk.".to_owned(),
            Some(entry) => {
                format!("The file before “{}”, {}", entry.commit.subject, ago(entry.commit.at, now()))
            }
        };
        let earlier = page.steps.get(at + 1).is_some_and(|step| step.before(&page.path).is_some());
        let later = if at > 0 { Some(at - 1) } else { None };
        let back = !(page.gone && at == 0);
        Some(
            h_flex()
                .flex_none()
                .flex_wrap()
                .gap_x_2()
                .gap_y_1()
                .px_3()
                .py_1()
                .bg(p.raised)
                .border_b_1()
                .border_color(p.line)
                .text_xs()
                .child(div().w(px(3.)).h(px(14.)).flex_none().bg(p.amber))
                .child(div().flex_1().min_w(px(150.)).text_color(p.text).child(SharedString::from(words)))
                .child(
                    Button::new("history-earlier")
                        .outline()
                        .xsmall()
                        .label("Earlier")
                        .tooltip("Take one more commit back")
                        .when(!earlier, |button| button.disabled(true).tooltip("The next commit back added the file"))
                        .on_click(cx.listener(move |this, _, _, cx| this.step_to(Some(at + 1), cx))),
                )
                .when(back, |bar| {
                    bar.child(
                        Button::new("history-later")
                            .outline()
                            .xsmall()
                            .label("Later")
                            .tooltip("Go one commit forward")
                            .on_click(cx.listener(move |this, _, _, cx| this.step_to(later, cx))),
                    )
                    .child(
                        Button::new("history-now")
                            .primary()
                            .xsmall()
                            .label("Back to now")
                            .tooltip(if fresh && !page.gone {
                                "See the file on disk"
                            } else {
                                "See the newest version"
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.step_to(None, cx))),
                    )
                }),
        )
    }

    fn code(&self, page: &Page, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if page.blame.lines.is_empty() {
            return message("This file is empty", "Its commits are listed below.", p);
        }
        let beside = self.beside();
        let count = if beside { page.blame.lines.len() } else { page.rows.len() };
        let height = parts::line_height(cx);
        let list = uniform_list(
            if beside { "history-lines" } else { "history-rows" },
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let Some(page) = this.page.clone() else { return Vec::new() };
                let now = now();
                range
                    .map(|ix| {
                        let row =
                            if beside { Row::Line(ix) } else { page.rows.get(ix).copied().unwrap_or(Row::Line(ix)) };
                        match row {
                            Row::Name(block) => this.name_row(&page, block, height, now, p, cx),
                            Row::Line(line) => this.line(&page, line, height, now, p, cx),
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.code_scroll)
        .size_full();
        self.sideways(parts::code_font(cx).size_full().child(list), page.widest, cx)
    }

    /// Lets code that is wider than its place move sideways, while the names stay.
    fn sideways(&self, list: Div, widest: usize, cx: &mut Context<Self>) -> AnyElement {
        let names = if self.beside() && self.picked.is_none() { NAMES } else { 0.0 };
        let room = (self.code_width() - names - 70.0).max(80.0);
        let most = (widest as f32 * Settings::get(cx).code_font_size * 0.62 - room).max(0.0);
        list.on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
            let delta = event.delta.pixel_delta(px(20.));
            let (x, y) = (f32::from(delta.x), f32::from(delta.y));
            let x = if event.modifiers.shift && x == 0.0 { y } else { x };
            if x == 0.0 || (x.abs() <= y.abs() && !event.modifiers.shift) {
                return;
            }
            let shift = (this.shift - x).clamp(0.0, most);
            if shift != this.shift {
                this.shift = shift;
                cx.notify();
            }
        }))
        .into_any_element()
    }

    /// Makes an element lead to whatever wrote these lines.
    fn leads(&self, element: Stateful<Div>, page: &Page, by: By, cx: &mut Context<Self>) -> Stateful<Div> {
        let step = match by {
            By::Commit(ix) => page.step_of(ix),
            _ => page.steps.first().filter(|step| step.entry.is_none()).map(|_| 0),
        };
        let session = if let By::Agent(ix) = by { page.sessions.get(ix).cloned() } else { None };
        element
            .role(Role::Button)
            .cursor_pointer()
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let next = over.then_some(by);
                if *over || this.hover == Some(by) {
                    this.hover = next;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(id) = session.clone() {
                    return this.state.update(cx, |state, cx| state.focus_on(Some(id), cx));
                }
                if let Some(step) = step {
                    this.pick(step, cx);
                }
            }))
    }

    fn name_row(
        &self,
        page: &Page,
        block: usize,
        height: f32,
        now: Millis,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(range) = page.blocks.get(block) else { return div().h(px(height)).into_any_element() };
        let by = page.by.get(range.start).copied().unwrap_or(By::Unfound);
        let names = self.names(page, range, now, cx);
        let theme = gpui_kit::component::Theme::global(cx);
        let row = h_flex()
            .id(("history-name", block))
            .h(px(height))
            .w_full()
            .gap_2()
            .pr_2()
            .font_family(theme.font_family.clone())
            .text_xs()
            .bg(if self.hover == Some(by) { p.lifted } else { p.raised })
            .border_t_1()
            .border_color(p.line)
            .aria_label(names.tip.clone())
            .child(div().w(px(3.)).h_full().flex_none().bg(page.tone(by, p)))
            .child(div().flex_none().max_w(px(150.)).truncate().child(names.name))
            .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(names.detail))
            .child(div().flex_none().text_color(p.muted).child(names.when));
        hint(self.leads(row, page, by, cx), names.tip).into_any_element()
    }

    fn line(&self, page: &Page, ix: usize, height: f32, now: Millis, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let blank = || div().h(px(height)).into_any_element();
        let (Some(line), Some(&by)) = (page.blame.lines.get(ix), page.by.get(ix)) else { return blank() };
        let Some(block) = page.block_of.get(ix).and_then(|&block| page.blocks.get(block)) else { return blank() };
        let tone = page.tone(by, p);
        let age =
            line.commit.and_then(|ix| page.blame.commits.get(ix)).map_or(0, |commit| history::age(commit.at, now));
        let beside = self.beside();
        let pointed = page.before.is_none() && self.desk.read(cx).line == Some(ix as u32 + 1);
        let number = ix as u32 + 1;
        let live = page.before.is_none();
        let path = page.path.clone();
        let names = beside.then(|| self.name_cell(page, by, block, ix, now, p, cx));
        let colours = self.colours.get(ix).map_or(&[][..], Vec::as_slice);
        h_flex()
            .h(px(height))
            .w_full()
            .when(self.hover == Some(by), |row| row.bg(p.raised))
            .when(pointed, |row| row.bg(p.lifted))
            // The first line of a block carries the line above it, so blocks read as one piece.
            .when(beside && ix == block.start && ix > 0, |row| row.border_t_1().border_color(p.line))
            .child(div().w(px(3.)).h_full().flex_none().bg(tone))
            .children(names)
            .child(div().w(px(3.)).h_full().flex_none().bg(age_colour(age, p)))
            .child(
                div()
                    .id(("history-line", ix))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .when(live, |cell| {
                        cell.on_click(cx.listener(move |this, _, _, cx| {
                            let path = path.clone();
                            this.desk.update(cx, |desk, cx| desk.open(path, Some(number), cx));
                        }))
                    })
                    .child(
                        div()
                            .w(px(38.))
                            .flex_none()
                            .pr(px(10.))
                            .text_right()
                            .text_xs()
                            .text_color(if pointed { p.text } else { p.faint })
                            .child(number.to_string()),
                    )
                    .child(self.shifted(parts::code(&line.text, colours, &[], p.lifted))),
            )
            .into_any_element()
    }

    fn shifted(&self, code: impl IntoElement) -> Div {
        div().flex_1().min_w_0().overflow_hidden().child(div().ml(px(-self.shift)).child(code))
    }

    /// The part of a block's names that stands beside this line: who on the first, why on the second.
    #[allow(clippy::too_many_arguments, reason = "one cell of one row")]
    fn name_cell(
        &self,
        page: &Page,
        by: By,
        block: &Range<usize>,
        ix: usize,
        now: Millis,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let names = self.names(page, block, now, cx);
        let theme = gpui_kit::component::Theme::global(cx);
        let cell = h_flex()
            .id(("history-cell", ix))
            .w(px(NAMES))
            .h_full()
            .flex_none()
            .gap_2()
            .px_2()
            .font_family(theme.font_family.clone())
            .text_xs()
            .aria_label(names.tip.clone());
        let cell = match ix - block.start {
            0 if block.len() == 1 => cell
                .child(div().flex_none().max_w(px(86.)).truncate().child(names.name))
                .child(div().flex_1().min_w_0().truncate().text_color(p.faint).child(names.detail))
                .child(div().flex_none().text_color(p.muted).child(names.when)),
            0 => cell
                .child(div().flex_1().min_w_0().truncate().child(names.name))
                .child(div().flex_none().text_color(p.muted).child(names.when)),
            1 => cell.child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(names.detail)),
            _ => cell,
        };
        hint(self.leads(cell, page, by, cx), names.tip).into_any_element()
    }

    fn step_row(&self, page: &Page, ix: usize, now: Millis, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(step) = page.steps.get(ix) else { return div().h(px(ROW)).into_any_element() };
        let entry = step.entry.as_ref();
        let (subject, author, tone) = match entry {
            Some(entry) => (entry.commit.subject.clone(), signed(entry), page.author_tone(&entry.commit.author, p)),
            None if page.gone => ("Deleted on disk, not committed".to_owned(), String::new(), p.lime),
            None => ("Changes that are not committed".to_owned(), String::new(), p.lime),
        };
        let counts = match (&step.change, entry) {
            (Some(change), _) => Some((change.added() as u32, change.removed() as u32)),
            (None, Some(entry)) => entry.counts,
            _ => None,
        };
        let when = entry.map(|entry| ago(entry.commit.at, now)).unwrap_or_default();
        // Commits after the one looked at have not happened yet in the file shown.
        let later = page.before.is_some_and(|before| ix <= before) && !(page.gone && page.before == Some(0));
        let ink = if later { p.faint } else { p.text };
        let by_hover = match self.hover {
            Some(By::Commit(commit)) => page.step_of(commit) == Some(ix),
            Some(_) => entry.is_none(),
            None => false,
        };
        let roomy = self.code_width() >= 460.0;
        let row = h_flex()
            .id(("history-step", ix))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{subject} {author} {when}")))
            .h(px(ROW))
            .w_full()
            .gap_2()
            .px_3()
            .text_xs()
            .text_color(ink)
            .cursor_pointer()
            .when(by_hover, |row| row.bg(p.raised))
            .when(self.picked == Some(ix), |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.raised))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.picked == Some(ix) {
                    this.unpick();
                    return cx.notify();
                }
                this.pick(ix, cx);
            }))
            .child(square(if later { tone.opacity(0.4) } else { tone }))
            .child(div().flex_1().min_w_0().truncate().child(SharedString::from(subject)))
            .when(roomy, |row| {
                row.child(
                    div().max_w(px(190.)).truncate().text_color(p.muted).child(SharedString::from(author.clone())),
                )
            })
            .children(counts.map(|(added, removed)| {
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(div().text_color(p.leaf).child(format!("+{added}")))
                    .child(div().text_color(p.coral).child(format!("−{removed}")))
            }))
            .child(
                div()
                    .flex_none()
                    .w(px(56.))
                    .text_right()
                    .text_color(p.muted)
                    .child(SharedString::from(when.trim_end_matches(" ago").to_owned())),
            );
        row.into_any_element()
    }

    fn commits(&self, page: &Page, p: Palette, cx: &mut Context<Self>) -> Div {
        let count = page.steps.iter().filter(|step| step.entry.is_some()).count();
        let title = match count {
            0 => "No commit has this file yet".to_owned(),
            history::LOG_LIMIT => format!("The latest {count} commits to this file"),
            _ => format!("{} to this file", plural(count, "commit")),
        };
        let rows = page.steps.len();
        let most = if self.code_width() >= NAMES_FROM { 7 } else { 5 };
        v_flex()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(p.line_strong)
            .child(
                h_flex()
                    .h(px(ROW))
                    .flex_none()
                    .px_3()
                    .gap_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().flex_none().child(title))
                    .when(rows > 0 && self.picked.is_none() && self.code_width() >= 400.0, |bar| {
                        bar.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.faint)
                                .child("Click one to see what it changed here"),
                        )
                    }),
            )
            .child(
                uniform_list(
                    "history-steps",
                    rows,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let Some(page) = this.page.clone() else { return Vec::new() };
                        let now = now();
                        range.map(|ix| this.step_row(&page, ix, now, p, cx)).collect()
                    }),
                )
                .track_scroll(&self.step_scroll)
                .h(px(ROW * rows.min(most) as f32)),
            )
    }

    /// What one step changed, in place of the file.
    fn detail_pane(&self, page: &Page, at: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(step) = page.steps.get(at) else { return div().into_any_element() };
        let detail = self.detail.as_ref().and_then(|detail| detail.as_ref().ok());
        let title = match &step.entry {
            Some(entry) => entry.commit.subject.clone(),
            None if page.gone => "Deleted on disk, not committed".to_owned(),
            None => "Changes that are not committed".to_owned(),
        };
        let others = detail.map(|detail| detail.others).filter(|&others| others > 0);
        let about = step.entry.as_ref().map(|entry| {
            let short = entry.commit.id.get(..7).unwrap_or(&entry.commit.id);
            let mut words = format!("{}, {}, commit {short}", signed(entry), ago(entry.commit.at, now()));
            if let Some(others) = others {
                words.push_str(&format!(". It also changed {}", plural(others, "other file")));
            }
            if let Some(old) = &entry.old_path {
                words.push_str(&format!(". The file was {old} before"));
            }
            words
        });
        let before = step.before(&page.path).is_some();
        let bar = v_flex()
            .flex_none()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex().gap_2().child(div().flex_1().min_w_0().text_sm().child(SharedString::from(title))).child(
                    Button::new("history-close")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Back to the whole file")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unpick();
                            this.shift = 0.0;
                            cx.notify();
                        })),
                ),
            )
            .children(about.map(|words| div().text_xs().text_color(p.muted).child(SharedString::from(words))))
            .child(
                h_flex()
                    .gap_2()
                    .pt_1()
                    .when(before, |row| {
                        row.child(
                            Button::new("history-before")
                                .outline()
                                .xsmall()
                                .label("See the file before this")
                                .tooltip("Goes back in time. Nothing on disk changes")
                                .on_click(cx.listener(move |this, _, _, cx| this.step_to(Some(at), cx))),
                        )
                    })
                    .when(!before, |row| {
                        row.child(
                            div().text_xs().text_color(p.faint).child("The file starts here. There is nothing before."),
                        )
                    }),
            );
        let body = match &self.detail {
            None => message("Reading the change", "", p),
            Some(Err(why)) => message("Nothing to show for this commit", why.clone(), p),
            Some(Ok(detail)) if detail.step == at => self.detail_lines(detail, p, cx),
            Some(Ok(_)) => div().into_any_element(),
        };
        v_flex().size_full().child(bar).child(div().flex_1().min_h_0().child(body)).into_any_element()
    }

    fn detail_lines(&self, detail: &Detail, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let height = parts::line_height(cx);
        let list = uniform_list(
            "history-detail",
            detail.lines.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let Some(Ok(detail)) = &this.detail else { return Vec::new() };
                range
                    .filter_map(|ix| detail.lines.get(ix).map(|line| this.detail_line(ix, line, height, p, cx)))
                    .collect()
            }),
        )
        .track_scroll(&self.detail_scroll)
        .size_full();
        self.sideways(parts::code_font(cx).size_full().child(list), detail.widest, cx)
    }

    fn detail_line(&self, ix: usize, line: &DetailLine, height: f32, p: Palette, cx: &App) -> AnyElement {
        let line: &ChangeLine = match line {
            DetailLine::Line(line) => line,
            DetailLine::Hunk(title) => {
                return div()
                    .h(px(height))
                    .w_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .bg(p.raised)
                    .font_family(gpui_kit::component::Theme::global(cx).font_family.clone())
                    .text_xs()
                    .text_color(p.muted)
                    .child(div().min_w_0().truncate().child(title.clone()))
                    .into_any_element();
            }
        };
        let (sign, ground, ink) = match line.kind {
            LineKind::Added => ("+", Some(p.added), p.leaf),
            LineKind::Removed => ("−", Some(p.removed), p.coral),
            LineKind::Context => ("", None, p.faint),
        };
        let number = line.new.or(line.old).map(|number| number.to_string()).unwrap_or_default();
        let colours = self.detail_colours.get(ix).map_or(&[][..], Vec::as_slice);
        h_flex()
            .h(px(height))
            .w_full()
            .when_some(ground, |row, ground| row.bg(ground))
            .child(div().w(px(44.)).flex_none().pr(px(8.)).text_right().text_xs().text_color(p.muted).child(number))
            .child(div().w(px(16.)).flex_none().text_color(ink).child(sign))
            .child(self.shifted(parts::code(&line.text, colours, &[], p.lifted)))
            .into_any_element()
    }

    fn picker(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.pick_rows(cx).len();
        v_flex()
            .size_full()
            .child(div().flex_none().p_1().child(Input::new(&self.filter).xsmall()))
            .when(rows == 0, |pane| {
                let words = if self.survey.is_some() { "No file matches the filter." } else { "Reading the files." };
                pane.child(div().px_3().py_2().text_xs().text_color(p.faint).child(words))
            })
            .child(
                uniform_list(
                    "history-picker",
                    rows,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let rows = this.pick_rows(cx);
                        range.filter_map(|ix| rows.get(ix).map(|row| this.pick_row(ix, row, p, cx))).collect()
                    }),
                )
                .track_scroll(&self.file_scroll)
                .flex_1()
                .min_h_0(),
            )
            .into_any_element()
    }

    /// Changed files first, then the rest, as far as they pass the filter.
    fn pick_rows(&self, cx: &App) -> Vec<Pick<'_>> {
        let Some(survey) = &self.survey else { return Vec::new() };
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let fits = |path: &str| query.is_empty() || path.to_lowercase().contains(&query);
        let changed: Vec<Pick> = survey.changes.iter().filter(|change| fits(&change.path)).map(Pick::Changed).collect();
        let known: std::collections::HashSet<&str> = survey.changes.iter().map(|change| change.path.as_str()).collect();
        let plain: Vec<Pick> = survey
            .files
            .iter()
            .map(String::as_str)
            .filter(|path| !known.contains(path) && fits(path))
            .map(Pick::Plain)
            .collect();
        let mut rows = Vec::with_capacity(changed.len() + plain.len() + 2);
        if !changed.is_empty() {
            rows.push(Pick::Title("Not committed"));
            rows.extend(changed);
        }
        if !plain.is_empty() {
            rows.push(Pick::Title("Other files"));
            rows.extend(plain);
        }
        rows
    }

    fn pick_row(&self, ix: usize, row: &Pick, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (path, change) = match row {
            Pick::Title(title) => {
                return h_flex().h(px(ROW)).px_2().text_xs().text_color(p.faint).child(*title).into_any_element();
            }
            Pick::Changed(change) => (change.path.as_str(), Some(*change)),
            Pick::Plain(path) => (*path, None),
        };
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let mark = change.map(|change| (change.status.letter(), parts::status_color(change.status, p)));
        let (letter, tone) = mark.unwrap_or(("", p.faint));
        let target = path.to_owned();
        let row = h_flex()
            .id(("history-file", ix))
            .role(Role::Button)
            .aria_label(SharedString::from(path.to_owned()))
            .h(px(ROW))
            .w_full()
            .gap(px(6.))
            .px_2()
            .text_xs()
            .cursor_pointer()
            .when(self.path.as_deref() == Some(path), |row| row.bg(p.lifted))
            .hover(|row| row.bg(p.raised))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picking = false;
                let target = target.clone();
                this.desk.update(cx, |desk, cx| desk.open(target, None, cx));
                cx.notify();
            }))
            .child(div().w(px(10.)).flex_none().text_color(tone).child(letter))
            .child(div().min_w_0().truncate().child(SharedString::from(name.to_owned())))
            .child(
                div().flex_1().min_w_0().truncate().text_color(p.faint).child(SharedString::from(folder.to_owned())),
            );
        hint(row, path.to_owned()).into_any_element()
    }

    fn body(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.picking && !self.has_picker() {
            return self.picker(p, cx);
        }
        if let Some(error) = &self.error {
            return message("Could not read the history of this file", error.clone(), p);
        }
        let Some(page) = self.page.clone() else {
            let none = self.survey.as_ref().is_some_and(|survey| survey.files.is_empty() && survey.changes.is_empty());
            return match none {
                true => message("There is no file here yet", "Add one, then press refresh.", p),
                false => message("Reading the history", "A long history takes a moment.", p),
            };
        };
        let main = match self.picked {
            Some(step) => self.detail_pane(&page, step, p, cx),
            None => self.code(&page, p, cx),
        };
        v_flex()
            .size_full()
            .children(self.banner(&page, p, cx).filter(|_| self.picked.is_none()))
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(main))
            .child(self.commits(&page, p, cx))
            .into_any_element()
    }
}

/// The author, and who the commit says helped.
fn signed(entry: &Entry) -> String {
    let others: Vec<&str> = entry.with.iter().map(String::as_str).filter(|name| *name != entry.commit.author).collect();
    if others.is_empty() {
        return entry.commit.author.clone();
    }
    format!("{} with {}", entry.commit.author, others.join(", "))
}

impl Render for History {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.recolour(p, cx);
        let width = self.width;
        let measure = cx.weak_entity();
        let picker = self.has_picker().then(|| {
            div().w(px(PICKER)).h_full().flex_none().border_r_1().border_color(p.line).child(self.picker(p, cx))
        });
        h_flex()
            .relative()
            .size_full()
            .items_start()
            .text_color(p.text)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = f32::from(bounds.size.width);
                        if (next - width).abs() < 1.0 {
                            return;
                        }
                        let measure = measure.clone();
                        cx.defer(move |cx| {
                            measure
                                .update(cx, |this, cx| {
                                    this.width = next;
                                    cx.notify();
                                })
                                .ok();
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(picker)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.header(p, cx))
                    .child(div().flex_1().min_h_0().w_full().child(self.body(p, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_well() {
        let now = 1e12;
        let of = |minutes: f64| ago(now - minutes * 60_000.0, now);
        let all = [of(0.0), of(5.0), of(180.0), of(1440.0 * 21.0), of(1440.0 * 100.0), of(1440.0 * 800.0)];
        assert_eq!(all, ["just now", "5m ago", "3h ago", "21d ago", "3mo ago", "2y ago"]);
    }
}
