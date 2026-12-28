//! Shows which shortcuts exist: a panel while the main key is held or a chord is half typed, and a
//! screen with all of them. Everything is read from the live keymap, so changed shortcuts are right too.

use std::time::Duration;

use gpui_kit::component::Sizable;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{Selectable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FontWeight, Global, KeyBinding, Keystroke,
    Modifiers, ModifiersChangedEvent, MouseDownEvent, ScrollEvent, SharedString, Subscription, Task, Window, canvas, div, px,
};
use serde::{Deserialize, Serialize};

use crate::own::{self, Command, Feature, RunCommand};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Palette;
use crate::views::palette::ACTIONS;

pub const FEATURE: Feature = Feature {
    key: KEY,
    name: "Shortcut hints",
    line: "Hold Ctrl, or cmd on a Mac, for a moment to see what it can do.",
    commands: &[Command { id: "hints.all", label: "Show all shortcuts", run: open }],
    open: Some(open),
    start: Some(start),
    overlay: Some(overlay),
    ..Feature::EMPTY
};

const KEY: &str = "hints";

/// How long half a chord waits before the panel helps. Someone who knows the chord never sees it.
const CHORD_AFTER: Duration = Duration::from_millis(350);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Hold {
    Short,
    #[default]
    Normal,
    Long,
}

impl Hold {
    const ALL: [(Self, &'static str); 3] = [(Self::Short, "Short"), (Self::Normal, "Normal"), (Self::Long, "Long")];

    fn time(self) -> Duration {
        Duration::from_millis(match self {
            Self::Short => 350,
            Self::Normal => 600,
            Self::Long => 1200,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    hold: Hold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Go,
    Panels,
    Do,
    Extras,
    Typing,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Self::Go => "Go to",
            Self::Panels => "Show or hide",
            Self::Do => "Do",
            Self::Extras => "Your extras",
            Self::Typing => "While typing",
        }
    }
}

/// One line of the panel: an action with one of its shortcuts.
#[derive(Clone, Debug, PartialEq)]
struct Hint {
    group: Group,
    label: SharedString,
    keys: Vec<Keystroke>,
}

/// What a text field's own shortcuts are called, in the order they are listed.
const TYPING: &[(&str, &str)] = &[
    ("Copy", "Copy"),
    ("Cut", "Cut"),
    ("Paste", "Paste"),
    ("Undo", "Undo"),
    ("Redo", "Redo"),
    ("SelectAll", "Select everything"),
    ("Search", "Find text"),
    ("Replace", "Replace text"),
];

/// Names a binding, or nothing for the many that move cursors and lists.
fn describe(binding: &KeyBinding, extras: &[(&'static str, &'static str)]) -> Option<(Group, SharedString)> {
    let action = binding.action();
    let name = action.name().rsplit("::").next().unwrap_or_default();
    if let Some(predicate) = binding.predicate() {
        let label = TYPING.iter().find(|(known, _)| *known == name)?.1;
        return (predicate.to_string() == "Input").then(|| (Group::Typing, label.into()));
    }
    if let Some(RunCommand(id)) = action.as_any().downcast_ref::<RunCommand>() {
        let (_, label) = extras.iter().find(|(known, _)| *known == id.as_ref())?;
        return Some((Group::Extras, (*label).into()));
    }
    let entry = ACTIONS.iter().find(|entry| (entry.action)().partial_eq(action))?;
    let trimmed = |prefix: &str| {
        let rest = entry.label.strip_prefix(prefix).unwrap_or(entry.label);
        let mut letters = rest.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect::<String>()).unwrap_or_default().into()
    };
    if entry.label.starts_with(Group::Go.title()) {
        return Some((Group::Go, trimmed("Go to ")));
    }
    if entry.label.starts_with(Group::Panels.title()) {
        return Some((Group::Panels, trimmed("Show or hide ")));
    }
    Some((Group::Do, entry.label.into()))
}

/// Every shortcut worth telling, grouped. Of two actions on the same keys only the one that wins is told.
fn collect<'a>(
    bindings: impl DoubleEndedIterator<Item = &'a KeyBinding>,
    extras: &[(&'static str, &'static str)],
) -> Vec<Hint> {
    let mut hints: Vec<Hint> = Vec::new();
    // Later bindings win, so they are read first.
    for binding in bindings.rev() {
        let Some((group, label)) = describe(binding, extras) else { continue };
        let keys: Vec<Keystroke> = binding.keystrokes().iter().map(|key| key.inner().clone()).collect();
        if hints.iter().any(|other| other.keys == keys && (other.group == group || group == Group::Typing)) {
            continue;
        }
        let taken = hints.iter().any(|other| other.keys == keys && other.group != Group::Typing);
        if !taken {
            hints.push(Hint { group, label, keys });
        }
    }
    hints.reverse();
    let place = |hint: &Hint| {
        let app = ACTIONS.iter().position(|entry| entry.label.to_lowercase().ends_with(&hint.label.to_lowercase()));
        let typing = TYPING.iter().position(|(_, label)| *label == hint.label.as_ref());
        (hint.group, if hint.group == Group::Typing { typing } else { app }.unwrap_or(usize::MAX))
    };
    hints.sort_by_key(place);
    hints
}

fn live(cx: &App) -> Vec<Hint> {
    let extras: Vec<_> = own::commands(Settings::get(cx)).map(|command| (command.id, command.label)).collect();
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    collect(keymap.bindings(), &extras)
}

/// The shortcuts still possible with these keys held.
fn within(hints: &[Hint], held: Modifiers) -> Vec<Hint> {
    let fits = |hint: &&Hint| hint.keys.first().is_some_and(|key| held.is_subset_of(&key.modifiers));
    hints.iter().filter(fits).cloned().collect()
}

/// What can follow the keys pressed so far, without those keys.
fn after(hints: &[Hint], pressed: &[Keystroke]) -> Vec<Hint> {
    let same = |a: &Keystroke, b: &Keystroke| a.key == b.key && a.modifiers == b.modifiers;
    hints
        .iter()
        .filter(|hint| hint.keys.len() > pressed.len() && hint.keys.iter().zip(pressed).all(|(a, b)| same(a, b)))
        .map(|hint| Hint { keys: hint.keys[pressed.len()..].to_vec(), ..hint.clone() })
        .collect()
}

fn is_main(held: Modifiers) -> bool {
    if cfg!(target_os = "macos") { held.platform } else { held.control }
}

#[derive(Clone, Debug, PartialEq)]
enum Shown {
    Held(Modifiers),
    Chord(Vec<Keystroke>),
}

struct Hints {
    held: Modifiers,
    /// A key or click came while the main key was down, so this is a shortcut and not a question.
    used: bool,
    shown: Option<Shown>,
    wait: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct Panel(Entity<Hints>);

impl Global for Panel {}

fn start(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let hints = cx.new(|cx| Hints {
        held: Modifiers::default(),
        used: false,
        shown: None,
        wait: None,
        _subscriptions: vec![
            {
                let hints = cx.weak_entity();
                cx.intercept_keystrokes(move |_, _, cx| {
                    hints.update(cx, Hints::spend).ok();
                })
            },
            cx.observe_pending_input(window, Hints::chord),
            // The release is never heard while another window is in front.
            cx.observe_window_activation(window, |this: &mut Hints, _, cx| this.hold(Modifiers::default(), cx)),
        ],
    });
    cx.set_global(Panel(hints));
}

/// Called by the shell, because GPUI only tells the focused element and its parents.
pub fn held(event: &ModifiersChangedEvent, _: &mut Window, cx: &mut App) {
    if !own::is_on(Settings::get(cx), KEY) {
        return;
    }
    let Some(hints) = cx.try_global::<Panel>().map(|panel| panel.0.clone()) else { return };
    hints.update(cx, |hints, cx| hints.hold(event.modifiers, cx));
}

impl Hints {
    fn hold(&mut self, held: Modifiers, cx: &mut Context<Self>) {
        self.held = held;
        if !is_main(held) {
            self.used = false;
            if matches!(self.shown, Some(Shown::Chord(_))) {
                return;
            }
            return self.hide(cx);
        }
        if self.used {
            return;
        }
        if self.shown.is_some() {
            self.shown = Some(Shown::Held(held));
            return cx.notify();
        }
        if self.wait.is_some() {
            return;
        }
        let hold = own::options::<Options>(Settings::get(cx), KEY).hold.time();
        self.wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(hold).await;
            this.update(cx, |this, cx| {
                this.wait = None;
                if is_main(this.held) && !this.used {
                    this.shown = Some(Shown::Held(this.held));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// The main key is doing something, so there is nothing to explain.
    fn spend(&mut self, cx: &mut Context<Self>) {
        self.used = is_main(self.held);
        if !matches!(self.shown, Some(Shown::Chord(_))) {
            self.hide(cx);
        }
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        self.wait = None;
        if self.shown.take().is_some() {
            cx.notify();
        }
    }

    /// Follows a chord: helps after a moment, and gives the user time to read.
    fn chord(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pressed: Vec<Keystroke> = window.pending_input_keystrokes().unwrap_or_default().to_vec();
        if pressed.is_empty() || !own::is_on(Settings::get(cx), KEY) {
            if matches!(self.shown, Some(Shown::Chord(_))) || self.wait.is_some() {
                self.hide(cx);
            }
            return;
        }
        if self.shown == Some(Shown::Chord(pressed.clone())) {
            return;
        }
        self.used = is_main(self.held);
        if after(&live(cx), &pressed).is_empty() {
            return self.hide(cx);
        }
        self.wait = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(CHORD_AFTER).await;
            this.update_in(cx, |this, window, cx| {
                this.wait = None;
                if window.pending_input_keystrokes() != Some(pressed.as_slice()) {
                    return;
                }
                // With nothing on the first keys alone, there is nothing to run into while reading.
                let alone = cx.all_bindings_for_input(&pressed).is_empty();
                this.shown = Some(Shown::Chord(pressed));
                if alone {
                    let owner = cx.entity();
                    window.defer(cx, move |window, cx| {
                        window.set_pending_input_timeout_paused(&owner, true, cx);
                    });
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

/// Listens for the mouse, and draws the panel when there is one. Idle, it is an empty spot.
fn overlay(_: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let hints = cx.try_global::<Panel>()?.0.clone();
    let shown = if window.has_active_dialog(cx) { None } else { hints.read(cx).shown.clone() };
    let listen = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let on = hints.clone();
            window.on_mouse_event(move |_: &MouseDownEvent, _, _, cx| on.update(cx, Hints::spend));
            window.on_mouse_event(move |_: &ScrollEvent, _, _, cx| hints.update(cx, Hints::spend));
        },
    )
    .absolute()
    .size_0();
    let p = Palette::of(cx);
    let panel = shown.and_then(|shown| panel(&shown, &live(cx), p, window));
    Some(div().absolute().inset_0().child(listen).children(panel).into_any_element())
}

fn panel(shown: &Shown, all: &[Hint], p: Palette, window: &Window) -> Option<AnyElement> {
    let (hints, lead) = match shown {
        Shown::Held(held) => (within(all, *held), None),
        Shown::Chord(pressed) => (after(all, pressed), Some(pressed)),
    };
    let nothing = hints.is_empty();
    let room = window.viewport_size().width - px(48.);
    Some(
        h_flex()
            .absolute()
            .bottom(px(20.))
            .left_0()
            .right_0()
            .justify_center()
            .child(
                v_flex()
                    .max_w(room)
                    .px_4()
                    .py_3()
                    .gap_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(p.line_strong)
                    .bg(p.raised)
                    .text_color(p.text)
                    .children(lead.map(|pressed| {
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .text_color(p.muted)
                            .children(pressed.iter().map(|key| Kbd::new(key.clone())))
                            .child("then")
                    }))
                    .when(nothing, |panel| {
                        panel.child(div().text_sm().text_color(p.muted).child("No shortcuts with these keys."))
                    })
                    .child(columns(&hints, false, p)),
            )
            .into_any_element(),
    )
}

/// The groups side by side. On the screen of all shortcuts they wrap.
fn columns(hints: &[Hint], wrap: bool, p: Palette) -> Div {
    let mut groups: Vec<(Group, Vec<&Hint>)> = Vec::new();
    for hint in hints {
        match groups.last_mut().filter(|(group, _)| *group == hint.group) {
            Some((_, list)) => list.push(hint),
            None => groups.push((hint.group, vec![hint])),
        }
    }
    let columns = groups.into_iter().map(|(group, list)| {
        v_flex()
            .flex_none()
            .w(px(if wrap { 250. } else { 210. }))
            .gap(px(2.))
            .child(
                div()
                    .pb_1()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.faint)
                    .child(group.title()),
            )
            .children(list.into_iter().map(|hint| {
                h_flex()
                    .h(px(if wrap { 30. } else { 24. }))
                    .gap_3()
                    .justify_between()
                    .child(div().min_w_0().truncate().text_sm().child(hint.label.clone()))
                    .child(h_flex().flex_none().gap_1().children(hint.keys.iter().map(|key| Kbd::new(key.clone()))))
            }))
    });
    h_flex()
        .items_start()
        .when(wrap, |row| row.flex_wrap().gap_x(px(36.)).gap_y(px(20.)))
        .when(!wrap, |row| row.gap_x(px(28.)))
        .children(columns)
}

fn open(_: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        window.close_all_dialogs(cx);
    }
    window.open_dialog(cx, move |dialog: Dialog, window, cx| {
        let size = window.viewport_size();
        let p = Palette::of(cx);
        let hints = live(cx);
        let hold = own::options::<Options>(Settings::get(cx), KEY).hold;
        let choices = Hold::ALL.map(|(value, label)| {
            let button = Button::new(label).xsmall().label(label).selected(hold == value).on_click(move |_, _, cx| {
                Settings::change(cx, |settings| own::set_options(settings, KEY, &Options { hold: value }));
            });
            if hold == value { button } else { button.ghost() }
        });
        let text = as_text(&hints);
        let main = if cfg!(target_os = "macos") { "cmd" } else { "Ctrl" };
        dialog.title("All shortcuts").w((size.width - px(48.)).min(px(910.))).margin_top(size.height * 0.1).child(
            v_flex()
                .gap_4()
                .child(
                    div()
                        .id("all-shortcuts")
                        .max_h(size.height * 0.68)
                        .overflow_y_scroll()
                        .child(columns(&hints, true, p)),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .pt_3()
                        .gap_2()
                        .border_t_1()
                        .border_color(p.line)
                        .text_sm()
                        .text_color(p.muted)
                        .child(format!("Hold {main} to see these. How long:"))
                        .child(h_flex().gap_1().children(choices))
                        .child(div().flex_1())
                        .child(Button::new("copy-shortcuts").small().label("Copy as text").on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        })),
                ),
        )
    });
}

fn as_text(hints: &[Hint]) -> String {
    let mut text = String::new();
    let mut last = None;
    for hint in hints {
        if last.replace(hint.group) != Some(hint.group) {
            text.push_str(&format!("{}{}\n", if text.is_empty() { "" } else { "\n" }, hint.group.title()));
        }
        let keys: Vec<String> = hint.keys.iter().map(Kbd::format).collect();
        text.push_str(&format!("  {}: {}\n", hint.label, keys.join(" ")));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::{NewSession, OpenPalette, ShowMap, ToggleChat};

    gpui_kit::actions!(hints_test, [Copy, MoveLeft]);

    fn key(text: &'static str) -> Keystroke {
        Keystroke::parse(text).unwrap()
    }

    fn hints() -> Vec<Hint> {
        let bindings = [
            KeyBinding::new("ctrl-c", Copy, Some("Input")),
            KeyBinding::new("ctrl-n", Copy, Some("Input")),
            KeyBinding::new("left", MoveLeft, Some("Input")),
            KeyBinding::new("ctrl-n", NewSession, None),
            KeyBinding::new("ctrl-shift-p", OpenPalette, None),
            KeyBinding::new("ctrl-j", OpenPalette, None),
            KeyBinding::new("ctrl-2", ShowMap, None),
            KeyBinding::new("ctrl-j", ToggleChat, None),
            KeyBinding::new("ctrl-e t", RunCommand("focus".into()), None),
            KeyBinding::new("ctrl-e x", RunCommand("gone".into()), None),
        ];
        collect(bindings.iter(), &[("focus", "Focus mode")])
    }

    fn labels(hints: &[Hint]) -> Vec<&str> {
        hints.iter().map(|hint| hint.label.as_ref()).collect()
    }

    #[test]
    fn tells_what_runs_and_nothing_that_cannot() {
        let hints = hints();
        assert_eq!(labels(&hints), ["The code map", "Chat", "Command palette", "New session", "Focus mode", "Copy"]);
        assert_eq!(hints[2].keys, [key("ctrl-shift-p")]);
        assert_eq!(hints[5].keys, [key("ctrl-c")]);
    }

    #[test]
    fn holding_more_keys_leaves_fewer() {
        let hints = hints();
        let main = Modifiers { control: true, ..Modifiers::default() };
        assert_eq!(within(&hints, main).len(), hints.len());
        assert_eq!(labels(&within(&hints, Modifiers { shift: true, ..main })), ["Command palette"]);
        assert!(within(&hints, Modifiers { alt: true, ..main }).is_empty());
    }

    #[test]
    fn half_a_chord_shows_what_follows() {
        let hints = hints();
        let next = after(&hints, &[key("ctrl-e")]);
        assert_eq!(labels(&next), ["Focus mode"]);
        assert_eq!(next[0].keys, [key("t")]);
        assert!(after(&hints, &[key("ctrl-n")]).is_empty());
        assert!(after(&hints, &[key("ctrl-e"), key("t")]).is_empty());
    }

    #[test]
    fn a_copied_list_has_a_title_per_group() {
        let text = as_text(&hints());
        assert!(text.starts_with("Go to\n  The code map: "));
        assert_eq!(text.lines().filter(|line| *line == "Do").count(), 1);
    }
}
