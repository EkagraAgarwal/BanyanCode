//! Adding, changing, moving and deleting one line, in its place in the list.

use banyan_client::prompts::lines::{Line, Scope, When};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Escape, Input};
use gpui_kit::component::{IconName, Selectable, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, div};

use super::View;
use crate::theme::Palette;
use crate::views::prompts::kit;

pub struct Editing {
    /// The line as it was. A new one has none.
    pub old: Option<String>,
    /// The group the editor shows in.
    pub from: When,
    when: When,
    scope: Scope,
    /// Delete was pressed once.
    sure: bool,
}

impl View {
    pub fn start(&mut self, line: Option<Line>, from: When, window: &mut Window, cx: &mut Context<Self>) {
        let text = line.as_ref().map(|line| line.text.clone()).unwrap_or_default();
        let scope = line.as_ref().map(|line| line.scope).unwrap_or_default();
        self.editing = Some(Editing { old: line.map(|line| line.text), from, when: from, scope, sure: false });
        self.note = None;
        self.text.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub fn save_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else { return };
        let (old, when, scope) = (editing.old.clone(), editing.when, editing.scope);
        let text = self.text.read(cx).value();
        let before = self.book.clone();
        let saved = match &old {
            Some(old) => self.book.edit(old, &text, when, scope),
            None => self.book.add(&text, when, scope),
        };
        let text = match saved {
            Ok(text) => text,
            Err(why) => {
                self.note = Some(why.into());
                return cx.notify();
            }
        };
        self.editing = None;
        self.note = None;
        self.keep(&before, cx);
        let draft = self.desk.read(cx).text(cx);
        match old {
            Some(old) => {
                let next = self.book.renamed(&draft, &old, &text);
                if next != draft.as_ref() {
                    self.desk.update(cx, |desk, cx| desk.set_text(next, window, cx));
                }
                self.match_draft(cx);
            }
            // Whoever adds a line wants it now.
            None => self.switch(&text, true, window, cx),
        }
    }

    fn delete_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.editing else { return };
        if !std::mem::replace(&mut editing.sure, true) {
            return cx.notify();
        }
        let Some(old) = self.editing.take().and_then(|editing| editing.old) else { return };
        if self.on.contains(&old) {
            self.switch(&old, false, window, cx);
        }
        let before = self.book.clone();
        self.book.remove(&old);
        self.keep(&before, cx);
        self.match_draft(cx);
    }

    fn shift(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(old) = self.editing.as_ref().and_then(|editing| editing.old.clone()) else { return };
        let before = self.book.clone();
        self.book.shift(&old, down);
        self.keep(&before, cx);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.note = None;
        cx.notify();
    }

    pub fn editor(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(editing) = &self.editing else { return div().into_any_element() };
        let old = editing.old.is_some();
        let groups = When::ALL.map(|when| {
            Button::new(("line-when", when as usize))
                .ghost()
                .xsmall()
                .label(when.title())
                .selected(editing.when == when)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(editing) = &mut this.editing {
                        editing.when = when;
                    }
                    cx.notify();
                }))
        });
        let scopes = [
            (Scope::Shared, "Every project", "Kept with your own files"),
            (Scope::Project, "This project", "Kept in the project's folder, so it can be shared with the team"),
        ]
        .map(|(scope, label, tip)| {
            Button::new(("line-scope", scope as usize))
                .ghost()
                .xsmall()
                .label(label)
                .tooltip(tip)
                .selected(editing.scope == scope)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(editing) = &mut this.editing {
                        editing.scope = scope;
                    }
                    cx.notify();
                }))
        });
        kit::card(p)
            .my_1()
            .on_action(cx.listener(|this, _: &Escape, _, cx| this.cancel(cx)))
            .child(Input::new(&self.text).small().aria_label("Line"))
            .child(kit::bar().gap_1().children(groups))
            .child(kit::bar().gap_1().children(scopes))
            .child(
                kit::bar()
                    .pt_1()
                    .child(
                        Button::new("save-line")
                            .primary()
                            .small()
                            .label(if old { "Save" } else { "Add line" })
                            .on_click(cx.listener(|this, _, window, cx| this.save_line(window, cx))),
                    )
                    .child(
                        Button::new("cancel-line")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
                    .child(div().flex_1())
                    .when(old, |bar| {
                        bar.child(
                            Button::new("shift-up")
                                .ghost()
                                .small()
                                .icon(IconName::ChevronUp)
                                .tooltip("Move up")
                                .on_click(cx.listener(|this, _, _, cx| this.shift(false, cx))),
                        )
                        .child(
                            Button::new("shift-down")
                                .ghost()
                                .small()
                                .icon(IconName::ChevronDown)
                                .tooltip("Move down")
                                .on_click(cx.listener(|this, _, _, cx| this.shift(true, cx))),
                        )
                        .child(
                            Button::new("delete-line")
                                .ghost()
                                .small()
                                .label(if editing.sure { "Really delete?" } else { "Delete" })
                                .on_click(cx.listener(|this, _, window, cx| this.delete_line(window, cx))),
                        )
                    }),
            )
            .into_any_element()
    }
}
