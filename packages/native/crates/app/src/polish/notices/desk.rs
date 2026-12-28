//! The corner of the stage where notices wait to be read.

use std::time::{Duration, Instant};

use gpui_kit::base::TOP_PRIORITY;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Context, FocusHandle, KeyBinding, KeyDownEvent, SharedString,
    Subscription, Task, Window, actions, deferred, div, ease_out_quint, px,
};

use super::QUIET;
use super::log::{Log, Tone};
use super::queue::Queue;
use crate::settings::Settings;
use crate::state;
use crate::theme::Palette;

actions!(notices, [ReadNotices]);

const STAY: u64 = 6000;
const WIDTH: f32 = 340.0;
const LINES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Key {
    Said(u64),
}

pub struct Desk {
    log: Log,
    queue: Queue<Key>,
    start: Instant,
    focus: FocusHandle,
    /// Where the keyboard was before it came here.
    back: Option<FocusHandle>,
    home: FocusHandle,
    hovered: bool,
    timer: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Desk {
    pub fn new(home: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let keys = if cfg!(target_os = "macos") { "cmd-shift-n" } else { "ctrl-shift-n" };
        cx.bind_keys([KeyBinding::new(keys, ReadNotices, None)]);
        // Open dialogs sit beside the shell, so the key is heard by the app and not by a view.
        let (weak, handle) = (cx.weak_entity(), window.window_handle());
        App::on_action(cx, move |_: &ReadNotices, cx| {
            let weak = weak.clone();
            cx.defer(move |cx| {
                handle.update(cx, |_, window, cx| weak.update(cx, |desk, cx| desk.enter(window, cx))).ok();
            });
        });
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |desk, _, cx| desk.hold(cx, true)),
            cx.on_focus_out(&focus, window, |desk, _, _, cx| {
                let hovered = desk.hovered;
                desk.hold(cx, hovered);
            }),
        ];
        Self {
            log: Log::default(),
            queue: Queue::default(),
            start: Instant::now(),
            focus,
            back: None,
            home,
            hovered: false,
            timer: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn notice(&mut self, text: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let queue = &self.queue;
        let id = self.log.add(text, state::now(), |id| queue.shows(&Key::Said(id)));
        if !QUIET.on(cx) {
            return window.push_notification(Notification::warning(text.clone()), cx);
        }
        let error = self.log.get(id).is_some_and(|entry| entry.tone == Tone::Error);
        self.show(Key::Said(id), (!error).then_some(STAY), cx);
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn show(&mut self, key: Key, stay: Option<u64>, cx: &mut Context<Self>) {
        self.queue.show(key, stay, self.now());
        self.wait(cx);
    }

    fn hold(&mut self, cx: &mut Context<Self>, held: bool) {
        self.queue.hold(held, self.now());
        self.wait(cx);
    }

    /// Repaints now, and once more when the next notice has had its time.
    fn wait(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.timer = self.queue.wait().map(|left| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(left)).await;
                this.update(cx, |desk, cx| {
                    desk.queue.advance(desk.now());
                    desk.wait(cx);
                })
                .ok();
            })
        });
    }

    fn close(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        let inside = self.focus.contains_focused(window, cx);
        self.queue.close(&key, self.now());
        if self.queue.keys().next().is_none() {
            self.hovered = false;
        }
        self.wait(cx);
        if inside {
            self.leave(window, cx);
        }
    }

    /// Moves the keyboard to the oldest notice, or back when it is already here.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.contains_focused(window, cx) {
            return self.leave(window, cx);
        }
        if self.queue.keys().next().is_none() {
            return;
        }
        self.back = window.focused(cx);
        self.focus.focus(window, cx);
        window.focus_next(cx);
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.back.take().unwrap_or_else(|| self.home.clone());
        back.focus(window, cx);
    }

    fn note(&self, key: Key, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Key::Said(id) = key;
        let entry = self.log.get(id)?;
        let tone = if entry.tone == Tone::Error { p.coral } else { p.muted };
        let note = h_flex()
            .items_start()
            .w_full()
            .gap_2()
            .pl_3()
            .pr_1()
            .py_1p5()
            .occlude()
            .rounded(px(Settings::get(cx).radius))
            .border_1()
            .border_color(p.line_strong)
            .bg(p.raised)
            .text_color(p.text)
            .text_sm()
            // As high as the first line of text, so the dot sits in its middle.
            .child(h_flex().flex_none().h(px(22.)).child(div().size(px(7.)).rounded_full().bg(tone)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(LiveRegion::new(("notice-text", id), entry.text.clone()).line_clamp(LINES).py(px(1.)))
                    .when(entry.times > 1, |body| {
                        body.child(div().text_xs().text_color(p.faint).child(format!("{} times", entry.times)))
                    }),
            )
            .child(
                Button::new(("close-notice", id))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip("Close")
                    .accessibility_label("Close this notice")
                    .on_click(cx.listener(move |desk, _, window, cx| desk.close(key, window, cx))),
            );
        if !Settings::get(cx).effects.motion {
            return Some(note.into_any_element());
        }
        let rise = Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint());
        Some(
            note.relative()
                .with_animation(("notice-in", id), rise, |note, done| note.opacity(done).top(px(8. * (1. - done))))
                .into_any_element(),
        )
    }
}

impl Render for Desk {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let keys: Vec<Key> = self.queue.keys().copied().collect();
        let newest = keys.last().copied();
        let notes: Vec<_> = keys.into_iter().filter_map(|key| self.note(key, p, cx)).collect();
        let Some(newest) = newest else { return div().into_any_element() };
        let corner = v_flex()
            .id("notices")
            .absolute()
            .left_3()
            .right_3()
            .bottom_3()
            .max_w(px(WIDTH))
            .gap_2()
            .track_focus(&self.focus)
            .on_hover(cx.listener(|desk, &over, window, cx| {
                desk.hovered = over;
                let held = over || desk.focus.contains_focused(window, cx);
                desk.hold(cx, held);
            }))
            .on_key_down(cx.listener(move |desk, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    desk.close(newest, window, cx);
                }
            }))
            .children(notes);
        // Above dialogs, because a change made in the settings can have a notice too.
        deferred(corner).with_priority(TOP_PRIORITY).into_any_element()
    }
}
