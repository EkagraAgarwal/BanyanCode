//! The form: one block for each part, with lists that grow by pressing Enter.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Backspace, Escape, Input, MoveDown, MoveUp, SignatureHelpNext, SignatureHelpPrevious, Textarea,
};
use gpui_kit::component::{Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, div};

use banyan_client::prompts::brief::{Check, Section};

use super::{LISTS, View};
use crate::theme::Palette;
use crate::views::prompts::kit;

pub fn placeholder(section: Section) -> &'static str {
    match section {
        Section::Goal | Section::Why => "",
        Section::Where => "Find a file or folder, or type a place",
        Section::Keep => "Something the agent should leave alone",
        Section::Limits => "No new packages",
        Section::Ask => "A test would have to be deleted",
        Section::Checks => "A command, or something to look at",
    }
}

impl View {
    /// Enter takes the marked match, or goes to the next line.
    pub fn entered(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.places.picked(id) {
            return self.choose(id, path, window, cx);
        }
        self.places.close(cx);
        let Some(at) = self.at(id) else { return };
        if self.rows[at].input.read(cx).value().trim().is_empty() {
            return;
        }
        let section = self.rows[at].section;
        self.add_line(section, at + 1, window, cx);
    }

    /// Goes to an empty line of this part, or makes one.
    fn add_line(&mut self, section: Section, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let waiting = self
            .rows
            .iter()
            .enumerate()
            .find(|(ix, row)| *ix >= at && row.section == section && row.input.read(cx).value().is_empty())
            .map(|(_, row)| row.id);
        let id = waiting.unwrap_or_else(|| self.insert_row(at, section, Check::default(), window, cx));
        self.focus_line(id, window, cx);
        cx.notify();
    }

    fn focus_line(&self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.at(id) {
            self.rows[at].input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn remove_line(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.at(id) else { return };
        let section = self.rows.remove(at).section;
        self.places.close(cx);
        let near = self.rows[..at].iter().rev().chain(&self.rows[at..]).find(|row| row.section == section);
        let near = near.map(|row| row.id);
        let near = near.unwrap_or_else(|| self.insert_row(at, section, Check::default(), window, cx));
        self.focus_line(near, window, cx);
        self.changed(cx);
    }

    fn move_line(&mut self, id: usize, down: bool, cx: &mut Context<Self>) {
        let Some(at) = self.at(id) else { return };
        let section = self.rows[at].section;
        let other = if down {
            (at + 1..self.rows.len()).find(|&ix| self.rows[ix].section == section)
        } else {
            (0..at).rev().find(|&ix| self.rows[ix].section == section)
        };
        let Some(other) = other else { return };
        self.rows.swap(at, other);
        self.places.close(cx);
        self.changed(cx);
    }

    fn flip(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(at) = self.at(id) else { return };
        self.rows[at].run = !self.rows[at].run;
        self.rows[at].chosen = true;
        self.changed(cx);
    }

    pub fn form(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let title = |section: Section, optional: bool| {
            h_flex()
                .gap_2()
                .child(kit::heading(section.title()))
                .when(optional, |row| row.child(kit::small("optional", p).pt_1().text_color(p.faint)))
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(kit::small(self.brief.summary(), p))
            .child(
                v_flex()
                    .gap_1()
                    .child(title(Section::Goal, false))
                    .child(Textarea::new(&self.goal).small().aria_label("Goal")),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(title(Section::Why, true))
                    .child(Textarea::new(&self.why).small().aria_label("Why it matters")),
            )
            .children(LISTS.map(|section| self.list(section, p, cx)))
            .child(kit::small("Enter adds a line. Alt with the up or down arrow moves it.", p).text_color(p.faint))
            .into_any_element()
    }

    fn list(&self, section: Section, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let ids: Vec<usize> = self.rows.iter().filter(|row| row.section == section).map(|row| row.id).collect();
        let end = self.rows.iter().rposition(|row| row.section == section).map_or(self.rows.len(), |at| at + 1);
        let last = ids.len().saturating_sub(1);
        let rows: Vec<_> =
            ids.into_iter().enumerate().map(|(ix, id)| self.line(id, ix == 0, ix == last, p, cx)).collect();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(
                h_flex().child(kit::heading(section.title())).child(div().flex_1()).child(
                    Button::new(("add-line", section as usize))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip("Add a line")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let first = this.rows.iter().position(|row| row.section == section).unwrap_or(end);
                            let empty = this.rows[first..]
                                .iter()
                                .any(|row| row.section == section && row.input.read(cx).value().is_empty());
                            this.add_line(section, if empty { first } else { end }, window, cx);
                        })),
                ),
            )
            .children(rows)
            .into_any_element()
    }

    fn line(&self, id: usize, first: bool, last: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.at(id).map(|at| &self.rows[at]) else { return div().into_any_element() };
        let alone = first && last;
        let blank = row.input.read(cx).value().is_empty();
        let open = self.places.open_for(id);
        v_flex()
            .id(("brief-line", id))
            .w_full()
            .min_w_0()
            .gap_1()
            .capture_action(cx.listener(move |this, _: &Backspace, window, cx| {
                let empty = this.at(id).is_some_and(|at| this.rows[at].input.read(cx).value().is_empty());
                if empty && !alone {
                    this.remove_line(id, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &SignatureHelpPrevious, _, cx| {
                this.move_line(id, false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(move |this, _: &SignatureHelpNext, _, cx| {
                this.move_line(id, true, cx);
                cx.stop_propagation();
            }))
            .when(open, |line| {
                line.capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                    this.places.step(-1, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                    this.places.step(1, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                    this.places.close(cx);
                    cx.stop_propagation();
                }))
            })
            .child(
                h_flex()
                    .w_full()
                    .gap(gpui_kit::px(2.))
                    .when(row.section == Section::Checks, |line| {
                        let (label, tip) = if row.run {
                            ("Run", "A command that has to pass. Press to make it something to look at.")
                        } else {
                            ("Look", "Something to look at. Press to make it a command to run.")
                        };
                        line.child(
                            Button::new(("check-kind", id))
                                .outline()
                                .xsmall()
                                .w(gpui_kit::px(44.))
                                .mr_1()
                                .label(label)
                                .tooltip(tip)
                                .on_click(cx.listener(move |this, _, _, cx| this.flip(id, cx))),
                        )
                    })
                    .child(
                        div().flex_1().min_w_0().child(Input::new(&row.input).small().aria_label(row.section.title())),
                    )
                    .when(!alone, |line| {
                        line.child(
                            Button::new(("line-up", id))
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronUp)
                                .tooltip("Move up")
                                .disabled(first)
                                .on_click(cx.listener(move |this, _, _, cx| this.move_line(id, false, cx))),
                        )
                        .child(
                            Button::new(("line-down", id))
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronDown)
                                .tooltip("Move down")
                                .disabled(last)
                                .on_click(cx.listener(move |this, _, _, cx| this.move_line(id, true, cx))),
                        )
                    })
                    .when(!alone || !blank, |line| {
                        line.child(
                            Button::new(("line-remove", id))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip("Remove this line")
                                .on_click(cx.listener(move |this, _, window, cx| this.remove_line(id, window, cx))),
                        )
                    }),
            )
            .when(open, |line| line.child(self.matches(id, p, cx)))
            .into_any_element()
    }
}
