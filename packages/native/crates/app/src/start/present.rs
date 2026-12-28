//! Presenter mode: larger text, less of what is personal, and the shortcuts being pressed.
//!
//! What was set before is kept in the settings file, so a quit or a crash cannot lose it.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{Sizable, StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, Global, InputPreference, KeyBinding, KeyContext, Keystroke, Subscription, Window, actions,
    div, px,
};
use serde::{Deserialize, Serialize};

use super::{Command, Piece, host, on};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;
use crate::views::palette::ACTIONS;

actions!(banyan_start, [TogglePresenting]);

const ID: &str = "present";

pub const PIECE: Option<Piece> = Some(Piece {
    commands: &[Command {
        label: "Start or stop presenting",
        about: "Larger text, no session list, no system notifications, and your shortcuts shown on screen.",
        run: |_, _, cx| toggle(cx),
    }],
    keys: Some(install),
    bar: Some(bar),
    overlay: Some(overlay),
    ..Piece::new(
        ID,
        "Presenter mode",
        "For sharing your screen. It hides the session list and system notifications. It cannot hide the title of \
         the open session, its cost, or names and paths in the chat, the palette and the code map. Open a session \
         you are happy to show.",
    )
});

/// The settings presenting changes, as they were before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Before {
    font_size: f32,
    code_font_size: f32,
    show_sessions: bool,
    notifications: bool,
}

const SAVED: &str = "present:saved:";
/// Text grows by this much, up to the largest size the settings allow.
const LARGER: f32 = 1.3;
const LARGEST: f32 = 20.0;

fn is_presenting(settings: &Settings) -> bool {
    settings.start_seen.iter().any(|fact| fact.starts_with(SAVED))
}

fn start(settings: &mut Settings) {
    if is_presenting(settings) {
        return;
    }
    let before = Before {
        font_size: settings.font_size,
        code_font_size: settings.code_font_size,
        show_sessions: settings.show_sessions,
        notifications: settings.notifications,
    };
    let Ok(saved) = serde_json::to_string(&before) else { return };
    settings.start_seen.insert(format!("{SAVED}{saved}"));
    settings.font_size = larger(settings.font_size);
    settings.code_font_size = larger(settings.code_font_size);
    settings.show_sessions = false;
    settings.notifications = false;
}

fn stop(settings: &mut Settings) {
    let saved = settings.start_seen.iter().find_map(|fact| fact.strip_prefix(SAVED).map(str::to_owned));
    settings.start_seen.retain(|fact| !fact.starts_with(SAVED));
    let Some(before) = saved.and_then(|saved| serde_json::from_str::<Before>(&saved).ok()) else { return };
    settings.font_size = before.font_size;
    settings.code_font_size = before.code_font_size;
    settings.show_sessions = before.show_sessions;
    settings.notifications = before.notifications;
}

fn larger(size: f32) -> f32 {
    (size * LARGER).round().clamp(size, LARGEST.max(size))
}

/// The key caps for a press, or none when it could be typed text.
fn caps(stroke: &Keystroke, typing: bool, mac: bool) -> Option<Vec<String>> {
    let held = stroke.modifiers;
    let named = stroke.key == "escape" || is_function_key(&stroke.key);
    let writes = stroke.key_char.as_deref().is_some_and(|text| text.chars().any(|c| !c.is_control()));
    let shortcut = held.platform || (held.control && !(held.alt && writes)) || (held.alt && !writes);
    if stroke.key.is_empty() || !(named || (shortcut && !typing)) {
        return None;
    }
    let (platform, alt) = if mac { ("Cmd", "Option") } else { ("Win", "Alt") };
    let modifiers = [(held.control, "Ctrl"), (held.alt, alt), (held.shift, "Shift"), (held.platform, platform)];
    let mut caps: Vec<String> =
        modifiers.iter().filter(|(held, _)| *held).map(|(_, label)| (*label).to_owned()).collect();
    caps.push(cap(&stroke.key));
    Some(caps)
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f').is_some_and(|number| number.parse::<u8>().is_ok_and(|number| (1..=35).contains(&number)))
}

fn cap(key: &str) -> String {
    match key {
        "escape" => "Esc".into(),
        "pageup" => "Page up".into(),
        "pagedown" => "Page down".into(),
        key if key.chars().count() == 1 => key.to_uppercase(),
        key => {
            let mut letters = key.chars();
            letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
        }
    }
}

struct Pressed {
    caps: Vec<String>,
    does: Option<&'static str>,
}

#[derive(Default)]
struct Presses {
    shown: Option<Pressed>,
    generation: u64,
    _keys: Vec<Subscription>,
}

impl Global for Presses {}

/// How long the last shortcut stays on screen.
const LINGER: Duration = Duration::from_millis(1800);

fn install(cx: &mut App) {
    let key = if cfg!(target_os = "macos") { "cmd-shift-f5" } else { "ctrl-shift-f5" };
    cx.bind_keys([KeyBinding::new(key, TogglePresenting, None)]);
    cx.on_action(|_: &TogglePresenting, cx| {
        if on(ID, cx) {
            toggle(cx);
        }
    });
    // The app closed while presenting, so what was there before is still waiting to come back.
    if is_presenting(Settings::get(cx)) {
        Settings::change(cx, stop);
    }
    let keys = vec![
        cx.intercept_keystrokes(|event, window, cx| {
            if !is_presenting(Settings::get(cx)) {
                return;
            }
            let typing = event.input_preference == InputPreference::CharacterInput;
            if let Some(caps) = caps(&event.keystroke, typing, cfg!(target_os = "macos")) {
                let does = meaning(&event.keystroke, window);
                show(Pressed { caps, does }, cx);
            }
        }),
        cx.observe_global::<Settings>(|cx| {
            if is_presenting(Settings::get(cx)) && !on(ID, cx) {
                Settings::change(cx, stop);
            }
        }),
    ];
    cx.set_global(Presses { _keys: keys, ..Default::default() });
}

fn toggle(cx: &mut App) {
    Settings::change(cx, |settings| if is_presenting(settings) { stop(settings) } else { start(settings) });
    cx.global_mut::<Presses>().shown = None;
    host::refresh(cx);
}

fn show(pressed: Pressed, cx: &mut App) {
    let presses = cx.global_mut::<Presses>();
    presses.shown = Some(pressed);
    presses.generation += 1;
    let generation = presses.generation;
    host::refresh(cx);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(LINGER).await;
        cx.update(|cx| {
            let presses = cx.global_mut::<Presses>();
            if presses.generation == generation {
                presses.shown = None;
                host::refresh(cx);
            }
        });
    })
    .detach();
}

/// What the app does on this shortcut, in the words of the palette.
fn meaning(stroke: &Keystroke, window: &Window) -> Option<&'static str> {
    ACTIONS.iter().find_map(|entry| {
        let action = (entry.action)();
        let binding =
            window.highest_precedence_binding_for_action_in_context(action.as_ref(), KeyContext::default())?;
        let [key] = binding.keystrokes() else { return None };
        (*key.modifiers() == stroke.modifiers && key.key() == stroke.key).then_some(entry.label)
    })
}

fn bar(_: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if !is_presenting(Settings::get(cx)) {
        return None;
    }
    let p = Palette::of(cx);
    let bar = h_flex()
        .flex_none()
        .w_full()
        .h(px(36.))
        .px_3()
        .gap_2()
        .border_t_1()
        .border_color(p.line)
        .bg(p.raised)
        .text_sm()
        .text_color(p.muted)
        .child(div().size(px(7.)).flex_none().rounded_full().bg(p.lime))
        .child(div().flex_1().min_w_0().truncate().child("Presenting"))
        .children(Kbd::global_binding_for_action(&TogglePresenting, window))
        .child(
            Button::new("stop-presenting")
                .ghost()
                .small()
                .label("Stop presenting")
                .on_click(|_, _, cx| toggle(cx)),
        );
    Some(bar.into_any_element())
}

fn overlay(_: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let p = Palette::of(cx);
    let pressed = cx.global::<Presses>().shown.as_ref()?;
    let caps = pressed.caps.iter().map(|cap| {
        div()
            .min_w(px(40.))
            .h(px(40.))
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .border_1()
            .border_color(p.line_strong)
            .bg(p.lifted)
            .text_color(p.text)
            .font_semibold()
            .child(cap.clone())
    });
    let keys = h_flex()
        .absolute()
        .left(px(16.))
        .bottom(px(52.))
        .p_2()
        .gap_2()
        .rounded(px(10.))
        .border_1()
        .border_color(p.line_strong)
        .bg(p.raised)
        .text_color(p.muted)
        .children(caps)
        .children(pressed.does.map(|does| div().px_2().child(does)));
    Some(keys.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(source: &'static str) -> Keystroke {
        Keystroke::parse(source).unwrap()
    }

    fn shown(source: &'static str) -> Option<String> {
        caps(&stroke(source), false, false).map(|caps| caps.join(" "))
    }

    #[test]
    fn puts_back_exactly_what_was_there() {
        let mut settings = Settings { font_size: 13.5, code_font_size: 11.0, ..Settings::default() };
        settings.start_seen.insert("hints:map".into());
        let before = settings.clone();
        start(&mut settings);
        assert!(is_presenting(&settings));
        assert_eq!((settings.font_size, settings.code_font_size), (18.0, 14.0));
        assert!(!settings.show_sessions && !settings.notifications);
        stop(&mut settings);
        assert_eq!(settings, before);
    }

    #[test]
    fn survives_a_quit_while_presenting() {
        let mut settings = Settings { font_size: 17.5, show_sessions: false, ..Settings::default() };
        let before = settings.clone();
        start(&mut settings);
        let file = serde_json::to_string(&settings).unwrap();
        let mut reopened = Settings::parse(&file, false);
        assert!(is_presenting(&reopened));
        stop(&mut reopened);
        assert_eq!(reopened, before);
    }

    #[test]
    fn starting_twice_keeps_the_first_values() {
        let mut settings = Settings::default();
        start(&mut settings);
        start(&mut settings);
        stop(&mut settings);
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn a_damaged_note_only_ends_presenting() {
        let mut settings = Settings::default();
        settings.start_seen.insert(format!("{SAVED}{{not json"));
        stop(&mut settings);
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn text_never_shrinks_and_stays_within_the_limit() {
        assert_eq!(larger(14.0), 18.0);
        assert_eq!(larger(19.0), 20.0);
        assert_eq!(larger(24.0), 24.0);
    }

    #[test]
    fn shows_shortcuts_and_named_keys() {
        assert_eq!(shown("ctrl-shift-p").as_deref(), Some("Ctrl Shift P"));
        assert_eq!(shown("ctrl-,").as_deref(), Some("Ctrl ,"));
        assert_eq!(shown("f1").as_deref(), Some("F1"));
        assert_eq!(shown("shift-f10").as_deref(), Some("Shift F10"));
        assert_eq!(shown("escape").as_deref(), Some("Esc"));
        assert_eq!(shown("alt-left").as_deref(), Some("Alt Left"));
        let mac = caps(&stroke("cmd-alt-k"), false, true).map(|caps| caps.join(" "));
        assert_eq!(mac.as_deref(), Some("Option Cmd K"));
    }

    #[test]
    fn never_shows_typed_text() {
        for typed in ["a->a", "shift-a->A", "f->f", "space-> ", "enter", "tab", "backspace", "left", "shift-1->!"] {
            assert_eq!(shown(typed), None, "{typed}");
        }
        // AltGr reaches the app as ctrl and alt, and Option writes letters on a Mac.
        assert_eq!(shown("ctrl-alt-q->@"), None);
        assert_eq!(shown("alt-s->ß"), None);
        assert_eq!(caps(&stroke("ctrl-alt-e"), true, false), None);
    }
}
