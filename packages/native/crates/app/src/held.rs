//! Shortcuts shown on the controls they work while the main key is held down: ctrl, or cmd on a Mac.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{Action, App, Context, Div, FontWeight, KeyBinding, Modifiers, SharedString, Task, div, px};

use crate::shell::Shell;
use crate::theme::Palette;

/// Long enough that an ordinary shortcut never shows them.
const HOLD: Duration = Duration::from_millis(450);

#[derive(Default)]
pub enum Held {
    #[default]
    No,
    Waiting(#[allow(dead_code)] Task<()>),
    Yes,
}

impl Held {
    /// Follows the keys that are down. Any other key beside the main one ends it.
    pub fn follow(shell: &mut Shell, down: Modifiers, cx: &mut Context<Shell>) {
        if down != Modifiers::secondary_key(cx) {
            return Self::end(shell, cx);
        }
        if matches!(shell.held, Self::No) {
            shell.held = Self::Waiting(cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(HOLD).await;
                shell
                    .update(cx, |shell, cx| {
                        shell.held = Self::Yes;
                        cx.notify();
                    })
                    .ok();
            }));
        }
    }

    pub fn end(shell: &mut Shell, cx: &mut Context<Shell>) {
        if matches!(std::mem::take(&mut shell.held), Self::Yes) {
            cx.notify();
        }
    }

    /// The key that runs an action together with the main key, on a small label. Nothing while the main key is up.
    pub fn badge(&self, action: &dyn Action, p: Palette, cx: &App) -> Option<Div> {
        if !matches!(self, Self::Yes) {
            return None;
        }
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let key = keymap.bindings_for_action(action).rev().find_map(|binding| key_of(binding, cx))?;
        Some(
            div()
                .absolute()
                .top(px(1.))
                .right(px(-1.))
                .min_w(px(15.))
                .px(px(3.))
                .flex()
                .justify_center()
                .rounded(p.corners.small)
                .border_1()
                .border_color(p.line_strong)
                .bg(p.lifted)
                .text_size(px(10.))
                .line_height(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(key),
        )
    }
}

fn key_of(binding: &KeyBinding, cx: &App) -> Option<SharedString> {
    let [stroke] = binding.keystrokes() else { return None };
    (*stroke.modifiers() == Modifiers::secondary_key(cx)).then(|| stroke.key().to_uppercase().into())
}

// Needs the toolkit's headless windows, which come with the driver feature.
#[cfg(all(test, feature = "driver"))]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::settings::Settings;
    use crate::shell::{self, ShowForest, ShowMap, StopAgent};
    use crate::state::{AppState, Source};

    #[gpui_kit::test]
    fn keys_show_once_the_main_key_is_held_and_go_with_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Settings::load(cx);
            shell::bind_keys(cx);
        });
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let state = cx.new(|cx| AppState::new(Source::Demo(None), cx));
            Shell::new(state, window, cx)
        });
        let shown = |cx: &mut gpui_kit::VisualTestContext, action: &dyn Action| {
            cx.update(|_, cx| shell.read(cx).held.badge(action, Palette::of(cx), cx).is_some())
        };
        let main = cx.update(|_, cx| Modifiers::secondary_key(cx));
        cx.simulate_modifiers_change(main);
        assert!(!shown(cx, &ShowMap), "not at once");
        cx.executor().advance_clock(HOLD * 2);
        assert!(shown(cx, &ShowMap) && shown(cx, &ShowForest) && shown(cx, &StopAgent));
        cx.simulate_modifiers_change(Modifiers::none());
        assert!(!shown(cx, &ShowMap));

        // A shortcut pressed at once never shows them.
        cx.simulate_modifiers_change(main);
        cx.simulate_keystrokes("ctrl-3");
        cx.executor().advance_clock(HOLD * 2);
        assert!(!shown(cx, &ShowMap));
    }
}
