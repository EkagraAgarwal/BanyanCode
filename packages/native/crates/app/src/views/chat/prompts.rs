//! What was asked for, kept in sight over a long answer, and the way from one prompt to the next.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable, StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Context, KeyBinding, ListOffset, SharedString, actions, div, px,
};

use super::Chat;
use super::overview;
use super::transcript::{Item, Kind, Row};
use crate::settings::Settings;
use crate::theme::Palette;

actions!(banyan, [PreviousPrompt, NextPrompt]);

const IN: Duration = Duration::from_millis(140);
const TALL: f32 = 34.0;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("alt-up", PreviousPrompt, None), KeyBinding::new("alt-down", NextPrompt, None)]);
}

fn asked(row: &Row) -> Option<&SharedString> {
    let Kind::One(item) = &row.kind else { return None };
    match &**item {
        Item::User { text, .. } | Item::Brief { text, .. } => Some(text),
        _ => None,
    }
}

/// The prompt before or after a place in the chat. `past` is whether that row's start is already out of sight.
fn beside(prompts: &[usize], top: usize, past: bool, on: bool) -> Option<usize> {
    if on {
        return prompts.iter().copied().find(|ix| *ix > top);
    }
    prompts.iter().rev().copied().find(|ix| *ix < top || (*ix == top && past))
}

impl Chat {
    fn prompts(&self) -> Vec<usize> {
        self.rows.iter().enumerate().filter(|(_, row)| asked(row).is_some()).map(|(ix, _)| ix).collect()
    }

    /// Goes to the prompt before or after what is on screen. After the last one comes the newest message.
    pub fn step_prompt(&mut self, on: bool, cx: &mut Context<Self>) {
        let place = self.scroller.read(cx).logical_scroll_top();
        let to = beside(&self.prompts(), place.item_ix, place.offset_in_item > px(1.), on);
        self.scroller.update(cx, |scroller, cx| match to {
            Some(ix) => {
                scroller.scroll_to_offset(ListOffset { item_ix: ix, offset_in_item: px(0.) }, cx);
            }
            None if on => scroller.scroll_to_end(cx),
            None => {}
        });
        cx.notify();
    }

    /// The prompt being answered where the chat is scrolled to, once it is out of sight itself.
    pub(super) fn prompt_bar(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let place = self.scroller.read(cx).logical_scroll_top();
        let prompts = self.prompts();
        let at = prompts.iter().rposition(|ix| *ix <= place.item_ix)?;
        let ix = prompts[at];
        // A long prompt that is still partly in view says itself what was asked.
        if ix == place.item_ix {
            return None;
        }
        let text = asked(&self.rows[ix])?.lines().map(str::trim).find(|line| !line.is_empty())?.to_owned();
        let settings = Settings::get(cx);
        let (motion, strip) = (settings.effects.motion, settings.chat_strip);
        let step = |id: &'static str, icon: IconName, tip: &'static str, on: bool, cx: &mut Context<Self>| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| this.step_prompt(on, cx)))
        };
        let bar = h_flex()
            .absolute()
            .top_0()
            .left_0()
            .right(px(if strip { overview::WIDTH } else { 0.0 }))
            .h(px(TALL))
            .pl_4()
            .pr_1()
            .gap_1()
            .bg(p.bg)
            .border_b_1()
            .border_color(p.line)
            .occlude()
            .child(
                div()
                    .id("asked")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .cursor_pointer()
                    .hover(|text| text.text_color(p.muted))
                    .child(SharedString::from(text))
                    .on_click(cx.listener(|this, _, _, cx| this.step_prompt(false, cx))),
            )
            .when(prompts.len() > 1, |bar| {
                bar.child(div().text_xs().text_color(p.faint).child(format!("{} of {}", at + 1, prompts.len())))
                    .child(step("prompt-back", IconName::ChevronUp, "Previous prompt", false, cx))
                    .child(step("prompt-on", IconName::ChevronDown, "Next prompt", true, cx))
            });
        if !motion {
            return Some(bar.into_any_element());
        }
        let slide = Animation::new(IN).with_easing(gpui_kit::ease_out_quint());
        let bar =
            bar.with_animation("prompt-bar", slide, |bar, along| bar.top(px((along - 1.0) * TALL)).opacity(along));
        Some(bar.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::beside;

    #[test]
    fn steps_go_from_prompt_step_prompt() {
        let prompts = [0, 4, 9];
        assert_eq!(beside(&prompts, 6, true, false), Some(4));
        assert_eq!(beside(&prompts, 4, true, false), Some(4));
        assert_eq!(beside(&prompts, 4, false, false), Some(0));
        assert_eq!(beside(&prompts, 0, false, false), None);
        assert_eq!(beside(&prompts, 4, false, true), Some(9));
        assert_eq!(beside(&prompts, 9, false, true), None);
        assert_eq!(beside(&[], 3, true, true), None);
    }
}
