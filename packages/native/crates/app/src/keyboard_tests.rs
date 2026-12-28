//! Goes through the real window with the keyboard alone, as someone without a mouse does.
//! `cargo test --locked -p banyan-app --features driver keyboard -- --nocapture` prints the order of the tab stops.

use gpui_kit::component::Root;
use gpui_kit::prelude::*;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::{App, Entity, Role, TestAppContext, Window, WindowHandle, px, size};

use crate::settings::Settings;
use crate::shell::{self, Shell};
use crate::state::{AppState, Source, Stage};

const EVERYTHING: &str = r#"{"effects":{"motion":false}}"#;
const STAGE_ONLY: &str =
    r#"{"show_sessions":false,"show_chat":false,"show_timeline":false,"effects":{"motion":false}}"#;

fn open(settings: &str, cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<AppState>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Settings::parse(settings, true));
        shell::bind_keys(cx);
    });
    let mut kept = None;
    let window = cx.open_window(size(px(1440.), px(900.)), |window, cx| {
        crate::theme::install(window, cx);
        let state = cx.new(|cx| AppState::new(Source::Demo, cx));
        kept = Some(state.clone());
        let shell = cx.new(|cx| Shell::new(state, window, cx));
        Root::new(shell, window, cx)
    });
    (window, kept.expect("the window was built"))
}

fn in_window<R>(
    window: WindowHandle<Root>,
    cx: &mut TestAppContext,
    act: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        act(window, cx)
    })
    .unwrap()
}

/// The innermost known element around the focus.
fn focused(window: &Window) -> Option<ElementSnapshot> {
    window
        .elements()
        .into_iter()
        .filter(|element| element.try_focused() == Ok(Some(true)))
        .max_by_key(|element| element.path().len())
}

fn name(window: &Window) -> String {
    focused(window).and_then(|element| element.label().map(str::to_owned)).unwrap_or_default()
}

/// Presses Tab until it comes back to where it began.
fn walk(window: &mut Window, cx: &mut App) -> Vec<ElementSnapshot> {
    let mut stops: Vec<ElementSnapshot> = Vec::new();
    for _ in 0..200 {
        window.press("tab", cx);
        let Some(stop) = focused(window) else { continue };
        if stops.first().is_some_and(|first| first.path() == stop.path()) {
            break;
        }
        stops.push(stop);
    }
    stops
}

#[gpui_kit::test]
fn tab_goes_through_the_shell_and_the_grove_in_order(cx: &mut TestAppContext) {
    let (window, _) = open(STAGE_ONLY, cx);
    let stops = in_window(window, cx, walk);
    let names: Vec<_> = stops.iter().map(|stop| stop.label().unwrap_or_default()).collect();
    println!("{names:#?}");
    assert!(stops.iter().all(|stop| stop.label().is_some_and(|label| !label.is_empty())), "{stops:#?}");
    let (bar, rest) = names.split_at(5);
    assert_eq!(bar, ["Sessions", "Search commands, sessions and files", "Settings", "Chat", "Grove"]);
    assert!(rest[0].starts_with("Tree of "), "{rest:?}");
    let (limbs, controls) = rest[1..].split_at(rest.len() - 3);
    assert!(limbs.len() > 1, "{rest:?}");
    assert!(limbs.iter().all(|limb| limb.contains(", ")), "a label tells its state: {limbs:?}");
    assert!(controls[0].starts_with("3D camera"), "{controls:?}");
    assert_eq!(controls[1], "Fit the whole tree");
}

#[gpui_kit::test]
fn everything_that_can_be_pressed_has_a_name(cx: &mut TestAppContext) {
    let (window, _) = open(EVERYTHING, cx);
    in_window(window, cx, |window, cx| {
        for stop in walk(window, cx) {
            println!("{:<16} {:?}", format!("{:?}", stop.role()), stop.label().unwrap_or("(no name)"));
        }
        let pressed = [Role::Button, Role::Tab, Role::Switch, Role::CheckBox, Role::Link];
        let nameless: Vec<_> = window
            .elements()
            .into_iter()
            .filter(|element| element.role().is_some_and(|role| pressed.contains(&role)))
            .filter(|element| element.label().is_none_or(str::is_empty))
            .collect();
        assert!(nameless.is_empty(), "{nameless:#?}");
        for landmark in ["Sessions", "Stage", "Time bar", "Chat"] {
            assert!(!window.find_all_by_label(landmark).is_empty(), "{landmark}");
        }
    });
}

#[gpui_kit::test]
fn arrow_keys_move_along_the_stage_tabs(cx: &mut TestAppContext) {
    let (window, state) = open(STAGE_ONLY, cx);
    in_window(window, cx, |window, cx| {
        for _ in 0..5 {
            window.press("tab", cx);
        }
        for (key, label) in
            [("right", "Code map"), ("end", "Terminal"), ("right", "Grove"), ("left", "Terminal"), ("home", "Grove")]
        {
            window.press(key, cx);
            assert_eq!((name(window).as_str(), state.read(cx).stage), (label, Stage::Grove), "after {key}");
        }
        window.press("end", cx);
        window.press("enter", cx);
        assert_eq!(state.read(cx).stage, Stage::Terminal);
        let selected: Vec<_> = window.find_all_by_role(Role::Tab).iter().map(|tab| tab.selected()).collect();
        assert_eq!(selected, [Some(false), Some(false), Some(false), Some(false), Some(true)]);
    });
}

#[gpui_kit::test]
fn f6_goes_through_the_window_and_comes_back_to_the_same_control(cx: &mut TestAppContext) {
    let (window, _) = open(EVERYTHING, cx);
    in_window(window, cx, |window, cx| {
        let place = |window: &Window| {
            let focused = focused(window).expect("something has the focus");
            focused.path().iter().map(ToString::to_string).rfind(|id| id.ends_with("-place")).unwrap_or_default()
        };
        let mut seen = Vec::new();
        for _ in 0..5 {
            window.press("f6", cx);
            seen.push(place(window));
        }
        assert_eq!(seen, ["sessions-place", "stage-place", "time-place", "chat-place", "sessions-place"]);
        window.press("f6", cx);
        window.press("tab", cx);
        let tree = name(window);
        assert!(tree.starts_with("Tree of "), "{tree}");
        window.press("shift-f6", cx);
        assert_eq!(place(window), "sessions-place");
        window.press("f6", cx);
        assert_eq!(name(window), tree);
    });
}

#[gpui_kit::test]
fn enter_picks_an_agent_and_arrows_go_to_the_next(cx: &mut TestAppContext) {
    let (window, state) = open(STAGE_ONLY, cx);
    in_window(window, cx, |window, cx| {
        for _ in 0..7 {
            window.press("tab", cx);
        }
        let first = name(window);
        window.press("enter", cx);
        let picked = state.read(cx).focus.clone();
        assert!(picked.is_some(), "{first}");
        window.press("down", cx);
        assert_ne!(name(window), first);
        window.press("space", cx);
        assert_ne!(state.read(cx).focus, picked);
        window.press("up", cx);
        assert_eq!(name(window), first);
    });
}

#[gpui_kit::test]
fn shortcuts_still_work_after_the_panel_with_the_focus_is_hidden(cx: &mut TestAppContext) {
    let (window, _) = open(EVERYTHING, cx);
    let toggle = if cfg!(target_os = "macos") { "cmd-j" } else { "ctrl-j" };
    in_window(window, cx, |window, cx| window.press("shift-f6", cx));
    for shown in [false, true] {
        in_window(window, cx, |window, cx| window.press(toggle, cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| Settings::get(cx).show_chat), shown);
    }
}

#[gpui_kit::test]
fn a_click_on_a_label_picks_its_agent(cx: &mut TestAppContext) {
    let (window, state) = open(STAGE_ONLY, cx);
    in_window(window, cx, |window, cx| {
        let limb = window
            .find_all_by_role(Role::Button)
            .into_iter()
            .find(|element| element.path().last().is_some_and(|id| id.to_string().starts_with("limb-")));
        let id = limb.expect("the demo has agents").path().last().cloned().unwrap();
        window.click(id.clone(), cx);
        let picked = state.read(cx).focus.as_ref().map(|focus| format!("limb-{focus}"));
        assert_eq!(picked, Some(id.to_string()));
    });
}
