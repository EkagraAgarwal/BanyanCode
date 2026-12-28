//! With motion off, nothing in the window may ask for another frame by itself.

use std::time::Duration;

use gpui_kit::TestAppContext;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Root, WindowExt};
use gpui_kit::prelude::*;

use crate::settings::Settings;
use crate::shell::Shell;
use crate::state::{AppState, Source, Stage};
use crate::theme;

/// Frames asked for beyond the few that settle the layout after each step of the demo.
fn restless_frames(motion: bool, stage: Stage, cx: &mut TestAppContext) -> usize {
    let text = format!(r#"{{"effects":{{"motion":{motion}}}}}"#);
    let state = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Settings::parse(&text, false));
        cx.new(|cx| AppState::new(Source::Demo, cx))
    });
    let shared = state.clone();
    let window = cx.add_window(|window, cx| {
        theme::install(window, cx);
        let shell = cx.new(|cx| Shell::new(shared, window, cx));
        Root::new(shell, window, cx)
    });
    state.update(cx, |state, cx| state.show(stage, cx));
    window
        .update(cx, |_, window, cx| window.push_notification(Notification::warning("A note that slides in"), cx))
        .expect("the window is open");
    let mut frames = 0;
    for _ in 0..40 {
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        for round in 0..6 {
            let asked = window.update(cx, |_, window, cx| window.simulate_next_frame(cx)).expect("the window is open");
            cx.run_until_parked();
            if round >= 3 {
                frames += asked;
            }
        }
    }
    frames
}

#[gpui_kit::test]
fn a_working_demo_stands_still_with_motion_off(cx: &mut TestAppContext) {
    assert_eq!(restless_frames(false, Stage::Grove, cx), 0);
}

#[gpui_kit::test]
fn the_code_map_stands_still_with_motion_off(cx: &mut TestAppContext) {
    assert_eq!(restless_frames(false, Stage::Map, cx), 0);
}

#[gpui_kit::test]
fn a_working_demo_moves_with_motion_on(cx: &mut TestAppContext) {
    assert!(restless_frames(true, Stage::Grove, cx) > 0);
}

#[gpui_kit::test]
fn the_kit_follows_the_motion_switch(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Settings::parse("{}", false));
        Settings::change(cx, |settings| settings.effects.motion = false);
        Settings::apply_motion(cx);
        assert!(cx.reduce_motion());
        Settings::change(cx, |settings| settings.effects.motion = true);
        assert!(Settings::get(cx).motion_chosen);
        assert!(!Settings::motion_is_stale(cx));
    });
}

#[gpui_kit::test]
fn an_untouched_switch_follows_the_system(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Settings::parse("{}", false));
        cx.set_reduce_motion(true);
        assert!(Settings::motion_is_stale(cx));
        Settings::follow_motion(cx);
        assert!(!Settings::get(cx).effects.motion);
        assert!(!Settings::get(cx).motion_chosen);
        cx.set_reduce_motion(false);
        Settings::follow_motion(cx);
        assert!(Settings::get(cx).effects.motion);
    });
}
