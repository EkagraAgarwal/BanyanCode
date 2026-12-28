//! The three places to pick from.

use std::ops::Range;
use std::sync::Arc;

use banyan_client::prompts::context::Span;
use banyan_client::prompts::{Size, grouped};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, SharedString, Window, canvas,
    div, px, uniform_list,
};

use super::super::kit;
use super::{Load, Open, Row, Tab, Text, View};
use crate::state::now;
use crate::theme::Palette;
use crate::words;

/// Below this height the page scrolls as a whole, with lists of a fixed height.
const SHORT: f32 = 330.;
const ROW: f32 = 24.;
/// A line of a minified file can be the whole file. Nobody reads past this.
const WIDEST: usize = 400;

fn clipped(line: &str) -> SharedString {
    if line.len() <= WIDEST {
        return line.replace('\t', "    ").into();
    }
    line.chars().take(WIDEST).map(|c| if c == '\t' { ' ' } else { c }).collect::<String>().into()
}

/// The folder in grey and the name after it, so the name is what stays when it is cut.
fn path(path: &str, p: Palette) -> Div {
    let cut = path.rfind('/').map_or(0, |ix| ix + 1);
    h_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .child(div().flex_none().max_w_full().truncate().child(SharedString::from(path[cut..].to_owned())))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .pl_2()
                .text_xs()
                .text_color(p.faint)
                .child(SharedString::from(path[..cut].trim_end_matches('/').to_owned())),
        )
}

impl View {
    fn list_box(&self) -> Div {
        // A list needs a height of its own once the page around it scrolls.
        if self.short { v_flex().w_full().flex_none().h(px(170.)) } else { v_flex().w_full().flex_1().min_h_0() }
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = |count: usize, name: &str| if count == 0 { name.to_owned() } else { format!("{name} {count}") };
        let tabs = [
            (Tab::Files, "Files".to_owned()),
            (Tab::Changes, count(self.changes.files.len(), "Changes")),
            (Tab::Output, count(self.outputs.len(), "Output")),
        ];
        let tabs = tabs.map(|(tab, label)| {
            Button::new(match tab {
                Tab::Files => "context-files",
                Tab::Changes => "context-changes",
                Tab::Output => "context-output",
            })
            .ghost()
            .small()
            .label(label)
            .selected(self.tab == tab)
            .on_click(cx.listener(move |this, _, _, cx| this.show(tab, cx)))
        });
        h_flex().flex_none().gap_1().children(tabs)
    }

    fn files(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if let Some(open) = &self.file {
            return self.lines(open, p, cx);
        }
        let list = match (&self.find_error, self.found.is_empty()) {
            (Some(error), _) => kit::empty(error.clone(), p).into_any_element(),
            (None, true) if self.recent => {
                kit::empty("Type part of a file's name. Files this session uses will show here too.", p)
                    .into_any_element()
            }
            (None, true) if self.finding.is_some() => kit::empty("No file found yet.", p).into_any_element(),
            (None, true) => kit::empty("No file matches. Try a shorter part of its name.", p).into_any_element(),
            _ => uniform_list(
                "context-found",
                self.found.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range.filter_map(|ix| this.found_row(ix, p, cx)).collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0()
            .into_any_element(),
        };
        v_flex()
            .w_full()
            .min_h_0()
            .when(!self.short, |pane| pane.flex_1())
            .gap_1()
            .child(div().flex_none().child(Input::new(&self.query).small().prefix(IconName::Search).cleanable(true)))
            .when(self.recent && !self.found.is_empty(), |pane| {
                pane.child(kit::small("Used in this session", p).px_2())
            })
            .child(self.list_box().child(list))
            .into_any_element()
    }

    fn found_row(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let file = self.found.get(ix)?.clone();
        let name = file.clone();
        Some(
            kit::row(("found", ix), false, p)
                .h(px(ROW))
                .py_0()
                .child(path(&name, p))
                .on_click(cx.listener(move |this, _, _, cx| this.open_file(&file, cx)))
                .into_any_element(),
        )
    }

    /// A file or an output with its line numbers, and what adding it would weigh.
    fn lines(&self, open: &Open, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let picked = self.picked();
        let weight = picked.as_ref().map(|(source, span)| open.text.size(*span, source));
        let note: SharedString = match (&open.load, open.selected, weight) {
            (Load::Loading, ..) => "Reading".into(),
            (Load::Failed(_), ..) => "".into(),
            (Load::Ready, None, weight) => {
                let count = open.text.lines.len();
                let noun = if count == 1 { "line" } else { "lines" };
                let tokens = grouped(weight.map_or(0, |size| size.tokens));
                let hint = "Click a line, then shift click or drag to pick more.";
                format!("{} {noun}, about {tokens} tokens. {hint}", grouped(count)).into()
            }
            (Load::Ready, Some(_), Some(size)) => size.label().into(),
            (Load::Ready, Some(_), None) => "".into(),
        };
        let add = picked.as_ref().map(|(_, span)| {
            let label = match open.selected {
                Some(span) => format!("Add {}", span.label()),
                None if self.tab == Tab::Files => "Add the whole file".to_owned(),
                None => "Add all of it".to_owned(),
            };
            let whole = open.text.size(*span, &open.source(self.tab, *span));
            Button::new("context-add")
                .primary()
                .small()
                .label(label)
                .tooltip(format!("Adds {} to the prompt", whole.label()))
                .on_click(cx.listener(|this, _, window, cx| this.add_picked(window, cx)))
        });
        let errors = (self.tab == Tab::Output && open.selected.is_none()).then(|| self.errors()).flatten();
        let errors = errors.map(|(source, body)| {
            Button::new("context-errors")
                .small()
                .label("Add the errors only")
                .tooltip(format!(
                    "Lines with errors and what is around them. {}",
                    Size::of(&source.block(&body)).label()
                ))
                .on_click(cx.listener(|this, _, window, cx| this.add_errors(window, cx)))
        });
        let body = match &open.load {
            Load::Loading => kit::empty("Reading the text.", p).into_any_element(),
            Load::Failed(error) => kit::empty(error.clone(), p).into_any_element(),
            Load::Ready if open.text.lines.is_empty() => kit::empty("There is nothing in it.", p).into_any_element(),
            Load::Ready => self.text(open, p, cx),
        };
        let title = if self.tab == Tab::Files {
            path(&open.name, p)
        } else {
            let first = open.name.lines().next().unwrap_or_default().to_owned();
            div().flex_1().min_w_0().truncate().font_family(cx.theme().mono_font_family.clone()).child(first)
        };
        v_flex()
            .w_full()
            .min_h_0()
            .when(!self.short, |pane| pane.flex_1())
            .gap_1()
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .gap_1()
                    .text_sm()
                    .child(
                        Button::new("context-back")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ArrowLeft)
                            .tooltip("Back to the list")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(title),
            )
            .child(self.list_box().child(body))
            .child(
                kit::bar()
                    .child(div().flex_1().min_w(px(140.)).text_xs().text_color(p.muted).child(note))
                    .when(open.selected.is_some(), |bar| {
                        bar.child(Button::new("context-none").ghost().small().label("Clear selection").on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(open) = this.open_mut() {
                                    open.selected = None;
                                }
                                cx.notify();
                            }),
                        ))
                    })
                    .children(errors)
                    .children(add),
            )
            .into_any_element()
    }

    fn text(&self, open: &Open, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (text, selected) = (open.text.clone(), open.selected);
        let digits = text.lines.len().to_string().len().max(2);
        div()
            .id("context-lines")
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .tab_index(0)
            .rounded(px(6.))
            .border_1()
            .border_color(p.line)
            .focus_visible(|list| list.border_color(p.line_strong))
            .bg(p.bg)
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(12.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let extend = event.keystroke.modifiers.shift;
                match event.keystroke.key.as_str() {
                    "up" => this.step(-1, extend, cx),
                    "down" => this.step(1, extend, cx),
                    "pageup" => this.step(-20, extend, cx),
                    "pagedown" => this.step(20, extend, cx),
                    _ => {}
                }
            }))
            .child(
                uniform_list(
                    "context-text",
                    text.lines.len(),
                    cx.processor(move |_, range: Range<usize>, _, cx| {
                        range.map(|ix| line(&text, ix, selected, digits, p, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&open.scroll)
                .flex_1()
                .min_h_0(),
            )
            .into_any_element()
    }

    fn change_list(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let list = match &self.changes.load {
            None | Some(Load::Loading) => kit::empty("Reading the changes.", p).into_any_element(),
            Some(Load::Failed(error)) => kit::empty(error.clone(), p).into_any_element(),
            Some(Load::Ready) if self.changes.files.is_empty() => {
                kit::empty("Nothing is changed since the last commit.", p).into_any_element()
            }
            Some(Load::Ready) => uniform_list(
                "context-changes-list",
                self.changes.rows.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range.filter_map(|ix| this.change_row(ix, p, cx)).collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0()
            .into_any_element(),
        };
        let parts = self.ticked();
        let count = self.changes.ticked.len();
        let size = Size::of(&parts.iter().map(|(source, body)| source.block(body)).collect::<Vec<_>>().join("\n\n"));
        let note = if count == 0 { "Tick the changes to add.".to_owned() } else { size.label() };
        v_flex()
            .w_full()
            .min_h_0()
            .when(!self.short, |pane| pane.flex_1())
            .gap_1()
            .child(self.list_box().child(list))
            .child(
                kit::bar()
                    .child(div().flex_1().min_w(px(140.)).text_xs().text_color(p.muted).child(note))
                    .child(Button::new("context-reload").ghost().small().label("Reload").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.changes.load = None;
                            this.load_changes(cx);
                        },
                    )))
                    .when(count > 0, |bar| {
                        let label = if count == 1 { "Add 1 change".to_owned() } else { format!("Add {count} changes") };
                        bar.child(
                            Button::new("context-add")
                                .primary()
                                .small()
                                .label(label)
                                .on_click(cx.listener(|this, _, window, cx| this.add_ticked(window, cx))),
                        )
                    }),
            )
            .into_any_element()
    }

    fn change_row(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let counts = |added: usize, removed: usize| {
            h_flex()
                .flex_none()
                .gap_1()
                .text_xs()
                .when(added > 0, |row| row.child(div().text_color(p.leaf).child(format!("+{added}"))))
                .when(removed > 0, |row| row.child(div().text_color(p.coral).child(format!("−{removed}"))))
        };
        let row = match *self.changes.rows.get(ix)? {
            Row::File(file) => {
                let changed = self.changes.files.get(file)?;
                let ticked =
                    (0..changed.hunks.len()).filter(|hunk| self.changes.ticked.contains(&(file, *hunk))).count();
                let sum = |of: fn(&super::Hunk) -> usize| changed.hunks.iter().map(of).sum::<usize>();
                h_flex()
                    .h(px(ROW))
                    .w_full()
                    .gap_2()
                    .px_2()
                    .text_sm()
                    .child(if changed.hunks.is_empty() {
                        div().w(px(16.)).into_any_element()
                    } else {
                        Checkbox::new(("tick-file", file))
                            .small()
                            .checked(ticked == changed.hunks.len())
                            .indeterminate(ticked > 0 && ticked < changed.hunks.len())
                            .accessibility_label(format!("All changes in {}", changed.path))
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                this.changes.tick_file(file, *on);
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                    .child(path(&changed.path, p))
                    .when(!changed.status.is_empty(), |row| row.child(kit::small(changed.status.clone(), p)))
                    .child(if changed.hunks.is_empty() {
                        kit::small("no text to show", p).into_any_element()
                    } else {
                        counts(sum(|hunk| hunk.added), sum(|hunk| hunk.removed)).into_any_element()
                    })
                    .into_any_element()
            }
            Row::Hunk(file, hunk) => {
                let content = self.changes.files.get(file)?.hunks.get(hunk)?;
                let key = (file, hunk);
                let ticked = self.changes.ticked.contains(&key);
                let open = self.changes.unfolded.contains(&key);
                h_flex()
                    .h(px(ROW))
                    .w_full()
                    .gap_2()
                    .pl(px(28.))
                    .pr_2()
                    .child(
                        Checkbox::new(SharedString::from(format!("tick-{file}-{hunk}")))
                            .small()
                            .checked(ticked)
                            .accessibility_label(format!("Change at {}", content.span.label()))
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                this.changes.tick(key, *on);
                                cx.notify();
                            })),
                    )
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("hunk-{file}-{hunk}")))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .gap_2()
                            .px_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .tab_index(0)
                            .hover(|row| row.bg(p.lifted))
                            .when(open, |row| row.bg(p.raised))
                            .child(kit::small(content.span.label(), p).flex_none())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .child(clipped(content.first())),
                            )
                            .child(counts(content.added, content.removed))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.changes.unfold(key);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
            Row::Line(file, hunk, line) => {
                let line = self.changes.files.get(file)?.hunks.get(hunk)?.lines.get(line)?;
                let back = match line.as_bytes().first() {
                    Some(b'+') => Some(p.added),
                    Some(b'-') => Some(p.removed),
                    _ => None,
                };
                div()
                    .h(px(ROW))
                    .pl(px(52.))
                    .pr_2()
                    .w_full()
                    .child(
                        h_flex()
                            .size_full()
                            .px_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(12.))
                            .when_some(back, |row, color| row.bg(color))
                            .child(clipped(line)),
                    )
                    .into_any_element()
            }
        };
        Some(row)
    }

    fn output_list(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if let Some(open) = &self.output {
            return self.lines(open, p, cx);
        }
        if self.outputs.is_empty() {
            let text = "No command has printed anything in this session yet. What it runs will be listed here.";
            return kit::empty(text, p).into_any_element();
        }
        self.list_box()
            .child(
                uniform_list(
                    "context-outputs",
                    self.outputs.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range.filter_map(|ix| this.output_row(ix, p, cx)).collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
            .into_any_element()
    }

    fn output_row(&self, ix: usize, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let output = self.outputs.get(ix)?;
        let command = output.command.lines().next().unwrap_or_default().to_owned();
        let example = output.id == "demo-output";
        Some(
            kit::row(("output", ix), false, p)
                .h(px(28.))
                .py_0()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(12.))
                        .child(command),
                )
                .when(example, |row| row.child(kit::tag("example", p.muted, p)))
                .when(output.failed, |row| row.child(kit::tag("failed", p.coral, p)))
                .child(kit::small(format!("{} ago", words::duration(now() - output.at)), p).flex_none())
                .on_click(cx.listener(move |this, _, _, cx| this.open_output(ix, cx)))
                .into_any_element(),
        )
    }
}

fn line(
    text: &Arc<Text>,
    ix: usize,
    selected: Option<Span>,
    digits: usize,
    p: Palette,
    cx: &mut Context<View>,
) -> AnyElement {
    let number = ix + 1;
    let on = selected.is_some_and(|span| span.contains(number));
    let error = text.errors.binary_search_by(|span| {
        if span.last < number {
            return std::cmp::Ordering::Less;
        }
        if span.first > number { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal }
    });
    let content = text.lines.get(ix).map(|line| clipped(line)).unwrap_or_default();
    h_flex()
        .id(("line", ix))
        .h(px(19.))
        .w_full()
        .overflow_hidden()
        .whitespace_nowrap()
        .cursor_text()
        .when(on, |row| row.bg(p.lifted))
        .hover(|row| row.bg(p.raised))
        .child(
            div()
                .flex_none()
                .w(px(digits as f32 * 7.6 + 18.))
                .pr_2()
                .text_right()
                .text_color(if on { p.text } else { p.faint })
                .child(number.to_string()),
        )
        .child(div().flex_none().w(px(2.)).h_full().mr_2().when(error.is_ok(), |mark| mark.bg(p.coral)))
        .child(div().flex_1().min_w_0().child(content))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.focus.focus(window, cx);
                if let Some(open) = this.open_mut() {
                    open.select(number, event.modifiers.shift);
                    open.dragging = true;
                }
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
            let Some(open) = this.open_mut().filter(|open| open.dragging) else { return };
            if event.pressed_button != Some(MouseButton::Left) {
                open.dragging = false;
                return;
            }
            let before = open.selected;
            open.select(number, true);
            if open.selected != before {
                cx.notify();
            }
        }))
        .into_any_element()
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let pane = match self.tab {
            Tab::Files => self.files(p, cx),
            Tab::Changes => self.change_list(p, cx),
            Tab::Output => self.output_list(p, cx),
        };
        let (measure, short) = (cx.entity().downgrade(), self.short);
        let watch = canvas(
            move |bounds, _, cx| {
                let next = f32::from(bounds.size.height) < SHORT;
                if next == short {
                    return;
                }
                let measure = measure.clone();
                cx.defer(move |cx| {
                    measure
                        .update(cx, |this, cx| {
                            this.short = next;
                            this.tray_open = !next;
                            cx.notify();
                        })
                        .ok();
                });
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        let pending = self.warning(p, cx);
        let tray = self.tray(p, cx);
        let page = if self.short {
            kit::page("context-page")
                .child(self.tabs(cx))
                .when_none(&pending, |page| page.child(pane))
                .children(pending)
                .child(tray)
                .into_any_element()
        } else {
            kit::fixed().pt_2().child(self.tabs(cx)).child(pane).children(pending).child(tray).into_any_element()
        };
        div().relative().size_full().child(watch).child(page)
    }
}
