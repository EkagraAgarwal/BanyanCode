//! What is in the prompt already, and the question before a secret goes in.

use banyan_client::prompts::context::{self as logic, Fresh};
use banyan_client::prompts::{Size, grouped};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, div, px};

use super::super::kit;
use super::{Checked, Held, View};
use crate::theme::Palette;

/// Secrets named one by one in the warning. The rest are counted.
const NAMED: usize = 4;

impl View {
    pub(super) fn warning(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.pending.as_ref()?;
        let many = pending.parts.len() > 1;
        let named = pending.secrets.iter().take(NAMED).map(|(part, secret)| {
            let place = pending.parts.get(*part).map_or("", |(source, _)| source.title());
            let line = pending.line(*part, secret.line);
            if many { format!("{} in {place}", secret.kind) } else { format!("{} on line {line}", secret.kind) }
        });
        let mut list: Vec<String> = named.collect();
        list.dedup();
        let rest = pending.secrets.len().saturating_sub(NAMED);
        if rest > 0 {
            list.push(format!("{rest} more"));
        }
        let lines = if pending.secrets.len() == 1 { "One line looks" } else { "Some lines look" };
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .p_2()
                .gap_2()
                .rounded(px(8.))
                .border_1()
                .border_color(p.amber)
                .bg(p.raised)
                .child(
                    div().text_sm().child(format!(
                        "{lines} like a secret: {}. The model will read what you add.",
                        list.join(", ")
                    )),
                )
                .child(
                    kit::bar()
                        .child(
                            Button::new("context-blank")
                                .primary()
                                .small()
                                .label("Blank and add")
                                .tooltip(format!("Puts {} where the secret was", logic::BLANK))
                                .on_click(cx.listener(|this, _, window, cx| this.settle_pending(true, window, cx))),
                        )
                        .child(
                            Button::new("context-as-is")
                                .small()
                                .label("Add as it is")
                                .on_click(cx.listener(|this, _, window, cx| this.settle_pending(false, window, cx))),
                        )
                        .child(Button::new("context-cancel").ghost().small().label("Cancel").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.pending = None;
                                cx.notify();
                            },
                        ))),
                )
                .into_any_element(),
        )
    }

    pub(super) fn tray(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.held.is_empty() {
            let text = match self.window(cx) {
                Some((name, limit, _)) if limit > 0.0 => {
                    format!("Nothing added yet. {name} can read about {} tokens.", grouped(limit as usize))
                }
                _ => "Nothing added yet.".to_owned(),
            };
            return div()
                .flex_none()
                .w_full()
                .pt_2()
                .border_t_1()
                .border_color(p.line)
                .child(kit::small(text, p).truncate())
                .into_any_element();
        }
        let total = self.held.iter().fold(Size::default(), |sum, held| Size {
            characters: sum.characters + held.size.characters,
            lines: sum.lines + held.size.lines,
            tokens: sum.tokens + held.size.tokens,
        });
        let count = self.held.len();
        let pieces = if count == 1 { "1 piece".to_owned() } else { format!("{count} pieces") };
        let mut summary = format!("{pieces} in the prompt, about {} tokens", grouped(total.tokens));
        if let Some((name, limit, used)) = self.window(cx)
            && let Some(share) = logic::share(total.tokens, limit)
        {
            summary.push_str(&format!(", {share} of what {name} can read."));
            if let Some(used) = used {
                summary.push_str(&format!(" The session fills {:.0}% now.", used * 100.0));
            }
        }
        let stale = self.held.iter().any(|held| self.is_stale(held));
        let open = self.tray_open;
        v_flex()
            .flex_none()
            .w_full()
            .pt_1()
            .gap_1()
            .border_t_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(if stale && !open { p.amber } else { p.muted })
                            .child(SharedString::from(summary)),
                    )
                    .child(
                        Button::new("context-check")
                            .ghost()
                            .xsmall()
                            .label("Check again")
                            .tooltip("Compare every piece with the files as they are now")
                            .on_click(cx.listener(|this, _, _, cx| this.check_again(cx))),
                    )
                    .child(
                        Button::new("context-tray")
                            .ghost()
                            .xsmall()
                            .label(if open { "Hide" } else { "Show" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tray_open = !this.tray_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(open, |tray| {
                let rows: Vec<_> =
                    self.held.iter().enumerate().map(|(ix, held)| self.held_row(ix, held, p, cx)).collect();
                tray.child(
                    v_flex()
                        .id("context-held")
                        .w_full()
                        .when(!self.short, |list| list.max_h(px(116.)).overflow_y_scroll())
                        .children(rows),
                )
            })
            .into_any_element()
    }

    fn is_stale(&self, held: &Held) -> bool {
        matches!(self.checked.get(&held.piece.text), Some(Checked::Done(fresh)) if *fresh != Fresh::Same)
    }

    fn held_row(&self, ix: usize, held: &Held, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let piece = held.piece.clone();
        let (note, renew) = match self.checked.get(&piece.text) {
            Some(Checked::Done(Fresh::Moved(source, body))) => {
                (Some(format!("moved to {}", source.detail())), Some((source.clone(), body.clone())))
            }
            Some(Checked::Done(Fresh::Changed(source, body))) => {
                (Some("not the same as the file now".to_owned()), Some((source.clone(), body.clone())))
            }
            Some(Checked::Done(Fresh::Gone)) => (Some("not in the project any more".to_owned()), None),
            Some(Checked::Failed(error)) => (Some(format!("not checked: {error}")), None),
            Some(Checked::Done(Fresh::Same)) | None => (None, None),
        };
        let warn = self.is_stale(held);
        let name = piece.source.title().rsplit('/').next().unwrap_or_default().to_owned();
        let removed = piece.clone();
        h_flex()
            .w_full()
            .min_w_0()
            .min_h(px(26.))
            .gap_2()
            .text_sm()
            .child(div().flex_shrink_1().min_w(px(40.)).truncate().child(SharedString::from(name)))
            .child(kit::small(piece.source.detail(), p).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(if warn { p.amber } else { p.faint })
                    .children(note.map(SharedString::from)),
            )
            .child(kit::small(format!("about {} tokens", grouped(held.size.tokens)), p).flex_none())
            .children(renew.map(|(source, body)| {
                Button::new(("context-refresh", ix))
                    .xsmall()
                    .label("Refresh")
                    .tooltip("Put the text as it is now here")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.refresh(&piece, source.clone(), body.clone(), window, cx);
                    }))
            }))
            .child(
                Button::new(("context-remove", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip("Take this out of the prompt")
                    .on_click(cx.listener(move |this, _, window, cx| this.remove(&removed, window, cx))),
            )
            .into_any_element()
    }
}

impl super::Pending {
    /// The line in the file or output, where the piece says which lines it holds.
    fn line(&self, part: usize, line: usize) -> usize {
        use logic::{Part, Source};
        match self.parts.get(part).map(|(source, _)| source) {
            Some(Source::File { span, .. } | Source::Output { part: Part::Lines(span), .. }) => span.first + line - 1,
            _ => line,
        }
    }
}
